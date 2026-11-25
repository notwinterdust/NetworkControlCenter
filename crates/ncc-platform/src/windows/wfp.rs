//! A thin, safe-ish wrapper over the Windows Filtering Platform (WFP) engine.
//!
//! Everything this module adds is tagged with [`PROVIDER_KEY`], so the daemon can
//! re-adopt its own filters after a crash and delete only them. Filters are
//! persistent, which is what makes `prearm_exe_rules` possible: the filter for an
//! image path exists before any process of that image has started.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;

use ncc_core::EnforceError;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{FWP_E_ALREADY_EXISTS, FWP_E_NOT_FOUND, HANDLE};
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmFilterCreateEnumHandle0,
    FwpmFilterDeleteById0, FwpmFilterDestroyEnumHandle0, FwpmFilterEnum0, FwpmFreeMemory0,
    FwpmGetAppIdFromFileName0, FwpmProviderAdd0, FwpmSubLayerAdd0, FwpmTransactionAbort0,
    FwpmTransactionBegin0, FwpmTransactionCommit0, FWPM_ACTION0, FWPM_ACTION0_0, FWPM_DISPLAY_DATA0,
    FWPM_FILTER0, FWPM_FILTER0_0, FWPM_FILTER_CONDITION0, FWPM_PROVIDER0, FWPM_SESSION0,
    FWPM_SUBLAYER0, FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_ACTION_TYPE, FWP_BYTE_BLOB,
    FWP_BYTE_BLOB_TYPE, FWP_CONDITION_FLAG_IS_LOOPBACK, FWP_CONDITION_VALUE0,
    FWP_CONDITION_VALUE0_0, FWP_MATCH_EQUAL, FWP_MATCH_FLAGS_ALL_SET, FWP_UINT8, FWP_UINT32,
    FWP_VALUE0, FWP_VALUE0_0, FWPM_CONDITION_ALE_APP_ID, FWPM_CONDITION_FLAGS,
    FWPM_FILTER_FLAG_PERSISTENT, FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
    FWPM_PROVIDER_FLAG_PERSISTENT, FWPM_SUBLAYER_FLAG_PERSISTENT,
};

/// `RPC_C_AUTHN_WINNT`; the only value `FwpmEngineOpen0` accepts on a local engine.
const RPC_C_AUTHN_WINNT: u32 = 10;
/// The sublayer sits above the built-in ones so our blocks win.
const SUBLAYER_WEIGHT: u16 = 0xFFFF;
/// Filter weights: block-all beats everything, the loopback permit beats the block.
const WEIGHT_GLOBAL_BLOCK: u8 = 1;
const WEIGHT_LOOPBACK_PERMIT: u8 = 15;
const WEIGHT_IMAGE_BLOCK: u8 = 10;

/// How many filters to ask for per enumeration page.
const ENUM_PAGE: u32 = 128;

pub const NAME_GLOBAL: &str = "ncc:global";
pub const NAME_GLOBAL_LOOPBACK: &str = "ncc:global-loopback";
pub const NAME_IMAGE_PREFIX: &str = "ncc:image:";

/// Our provider key. Hard-coded so a new daemon build re-adopts the objects an
/// older one installed instead of orphaning them.
static PROVIDER_KEY: GUID = GUID::from_u128(0xb7a0f0a1_1111_4a2b_9c3d_000000000001);
/// Our sublayer key.
static SUBLAYER_KEY: GUID = GUID::from_u128(0xb7a0f0a1_1111_4a2b_9c3d_000000000002);

/// The four ALE layers every filter of ours is installed on.
const ALE_LAYERS: [GUID; 4] = [
    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
    FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
];

/// What an enumerated filter of ours is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OurFilterKind {
    Image(String),
    Global,
    LoopbackPermit,
}

/// One filter of ours, re-adopted during `init`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OurFilter {
    pub id: u64,
    pub kind: OurFilterKind,
}

/// A WFP-specific failure. `Missing` is not an error: the image simply does not
/// exist yet, so the caller records it as *pending*.
#[derive(Debug)]
pub enum WfpError {
    Missing,
    Failed(String),
}

impl From<WfpError> for EnforceError {
    fn from(err: WfpError) -> Self {
        match err {
            WfpError::Missing => EnforceError::Failed("the image does not exist yet".to_string()),
            WfpError::Failed(message) => EnforceError::Failed(message),
        }
    }
}

/// An open WFP engine handle plus the helpers that add and remove our filters.
///
/// The handle is an opaque kernel object and the WFP API is documented as safe to
/// call from any thread, so the `Send`/`Sync` impls below are sound.
pub struct WfpSession {
    engine: HANDLE,
}

// SAFETY: WFP engine handles are process-wide kernel objects; all `Fwpm*` calls
// are thread-safe.
unsafe impl Send for WfpSession {}
unsafe impl Sync for WfpSession {}

impl WfpSession {
    /// Open a session against the local filter engine. Needs an elevated token.
    pub fn open() -> Result<Self, EnforceError> {
        let session = FWPM_SESSION0 {
            txnWaitTimeoutInMSec: 0,
            ..Default::default()
        };
        let mut engine = HANDLE(ptr::null_mut());
        let rc = unsafe {
            FwpmEngineOpen0(PCWSTR::null(), RPC_C_AUTHN_WINNT, None, Some(&session), &mut engine)
        };
        if rc != 0 {
            return Err(EnforceError::Unsupported(format!(
                "could not open the WFP engine ({}); the helper needs Administrator rights",
                error_text(rc)
            )));
        }
        Ok(Self { engine })
    }

    /// Create the provider and sublayer if they are not there yet. Idempotent.
    pub fn ensure_provider_and_sublayer(&self) -> Result<(), EnforceError> {
        let name = HSTRING::from("ncc");
        let display_data = FWPM_DISPLAY_DATA0 {
            name: PWSTR(name.as_ptr() as *mut u16),
            description: PWSTR::null(),
        };
        let provider = FWPM_PROVIDER0 {
            providerKey: PROVIDER_KEY,
            displayData: display_data,
            flags: FWPM_PROVIDER_FLAG_PERSISTENT,
            ..Default::default()
        };
        let rc = unsafe { FwpmProviderAdd0(self.engine, &provider, None) };
        if rc != 0 && rc != FWP_E_ALREADY_EXISTS.0 as u32 {
            return Err(EnforceError::Failed(format!(
                "could not add the WFP provider: {}",
                error_text(rc)
            )));
        }

        let sublayer = FWPM_SUBLAYER0 {
            subLayerKey: SUBLAYER_KEY,
            displayData: display_data,
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            providerKey: &PROVIDER_KEY as *const GUID as *mut GUID,
            weight: SUBLAYER_WEIGHT,
            ..Default::default()
        };
        let rc = unsafe { FwpmSubLayerAdd0(self.engine, &sublayer, None) };
        if rc != 0 && rc != FWP_E_ALREADY_EXISTS.0 as u32 {
            return Err(EnforceError::Failed(format!(
                "could not add the WFP sublayer: {}",
                error_text(rc)
            )));
        }
        Ok(())
    }

    pub fn transaction_begin(&self) -> Result<(), EnforceError> {
        let rc = unsafe { FwpmTransactionBegin0(self.engine, 0) };
        if rc != 0 {
            return Err(EnforceError::Failed(format!(
                "could not begin a WFP transaction: {}",
                error_text(rc)
            )));
        }
        Ok(())
    }

    pub fn transaction_commit(&self) -> Result<(), EnforceError> {
        let rc = unsafe { FwpmTransactionCommit0(self.engine) };
        if rc != 0 {
            unsafe { FwpmTransactionAbort0(self.engine) };
            return Err(EnforceError::Failed(format!(
                "the WFP transaction could not be committed: {}",
                error_text(rc)
            )));
        }
        Ok(())
    }

    /// Block every instance of the image at `path` on all four ALE layers.
    pub fn add_image_block(&self, path: &str) -> Result<Vec<u64>, WfpError> {
        // The app id is a blob keyed on the *path*: every process started from it
        // matches, which is what `Granularity::Image` means on Windows.
        let filename = HSTRING::from(path);
        let mut appid: *mut FWP_BYTE_BLOB = ptr::null_mut();
        let rc = unsafe { FwpmGetAppIdFromFileName0(PCWSTR(filename.as_ptr()), &mut appid) };
        if rc != 0 {
            return if rc == FWP_E_NOT_FOUND.0 as u32 || rc == ERROR_FILE_NOT_FOUND {
                Err(WfpError::Missing)
            } else {
                Err(WfpError::Failed(format!(
                    "could not resolve the app id for {path}: {}",
                    error_text(rc)
                )))
            };
        }
        // The blob is owned by the engine once the filter is added; freeing it
        // early (or leaking it on an early return) both happen below.
        let result = self.add_block_with_condition(
            &format!("{NAME_IMAGE_PREFIX}{path}"),
            WEIGHT_IMAGE_BLOCK,
            FWPM_CONDITION_ALE_APP_ID,
            FWP_MATCH_EQUAL,
            FWP_BYTE_BLOB_TYPE,
            FWP_CONDITION_VALUE0_0 { byteBlob: appid },
        );
        let mut free = appid as *mut c_void;
        unsafe { FwpmFreeMemory0(&mut free) };
        result
    }

    /// Install the block-all plus loopback-permit pair on all four layers.
    pub fn add_global_block(&self) -> Result<Vec<u64>, EnforceError> {
        let mut ids = Vec::with_capacity(ALE_LAYERS.len() * 2);
        for layer in ALE_LAYERS {
            ids.push(self.add_filter(&FilterSpec {
                name: NAME_GLOBAL,
                layer,
                action: FWP_ACTION_BLOCK,
                weight: WEIGHT_GLOBAL_BLOCK,
                conditions: Vec::new(),
            })?);

            // Loopback must stay usable so the app can still reach its own helper.
            let conditions = vec![make_condition(
                FWPM_CONDITION_FLAGS,
                FWP_MATCH_FLAGS_ALL_SET,
                FWP_UINT32,
                FWP_CONDITION_VALUE0_0 {
                    uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                },
            )];
            ids.push(self.add_filter(&FilterSpec {
                name: NAME_GLOBAL_LOOPBACK,
                layer,
                action: FWP_ACTION_PERMIT,
                weight: WEIGHT_LOOPBACK_PERMIT,
                conditions,
            })?);
        }
        Ok(ids)
    }

    /// Remove our filters by id. Already-gone ids are not an error.
    pub fn remove_filters(&self, ids: &[u64]) -> Result<(), EnforceError> {
        for id in ids {
            let rc = unsafe { FwpmFilterDeleteById0(self.engine, *id) };
            if rc != 0 && rc != FWP_E_NOT_FOUND.0 as u32 {
                return Err(EnforceError::Failed(format!(
                    "could not delete the WFP filter {id}: {}",
                    error_text(rc)
                )));
            }
        }
        Ok(())
    }

    /// Every persistent filter that still carries our provider key.
    pub fn enumerate_ours(&self) -> Result<Vec<OurFilter>, EnforceError> {
        let mut enum_handle = HANDLE(ptr::null_mut());
        let rc = unsafe { FwpmFilterCreateEnumHandle0(self.engine, None, &mut enum_handle) };
        if rc != 0 {
            return Err(EnforceError::Failed(format!(
                "could not create a WFP filter enum handle: {}",
                error_text(rc)
            )));
        }

        let mut ours = Vec::new();
        loop {
            let mut entries: *mut *mut FWPM_FILTER0 = ptr::null_mut();
            let mut count: u32 = 0;
            let rc = unsafe {
                FwpmFilterEnum0(self.engine, enum_handle, ENUM_PAGE, &mut entries, &mut count)
            };
            if rc != 0 {
                let mut free = entries as *mut c_void;
                unsafe { FwpmFreeMemory0(&mut free) };
                unsafe { FwpmFilterDestroyEnumHandle0(self.engine, enum_handle) };
                return Err(EnforceError::Failed(format!(
                    "could not enumerate the WFP filters: {}",
                    error_text(rc)
                )));
            }
            if count == 0 {
                break;
            }
            for index in 0..count as usize {
                let filter = unsafe { *entries.add(index) };
                if filter.is_null() {
                    continue;
                }
                if let Some(ours_filter) = classify(unsafe { &*filter }) {
                    ours.push(ours_filter);
                }
            }
            let mut free = entries as *mut c_void;
            unsafe { FwpmFreeMemory0(&mut free) };
            if count < ENUM_PAGE {
                break;
            }
        }
        unsafe { FwpmFilterDestroyEnumHandle0(self.engine, enum_handle) };
        Ok(ours)
    }

    fn add_filter(&self, spec: &FilterSpec<'_>) -> Result<u64, EnforceError> {
        self.add_block_with_parts(
            spec.name,
            spec.layer,
            spec.action,
            spec.weight,
            &spec.conditions,
        )
    }

    /// Shared body of `add_image_block` and `add_filter`: build `FWPM_FILTER0` and
    /// add it on every ALE layer.
    #[allow(clippy::too_many_arguments)]
    fn add_block_with_condition(
        &self,
        name: &str,
        weight: u8,
        field: GUID,
        match_type: windows::Win32::NetworkManagement::WindowsFilteringPlatform::FWP_MATCH_TYPE,
        value_type: windows::Win32::NetworkManagement::WindowsFilteringPlatform::FWP_DATA_TYPE,
        value: FWP_CONDITION_VALUE0_0,
    ) -> Result<Vec<u64>, WfpError> {
        let mut ids = Vec::with_capacity(ALE_LAYERS.len());
        for layer in ALE_LAYERS {
            let conditions = vec![make_condition(field, match_type, value_type, value)];
            let id = self
                .add_block_with_parts(name, layer, FWP_ACTION_BLOCK, weight, &conditions)
                .map_err(|err| WfpError::Failed(err.to_string()))?;
            ids.push(id);
        }
        Ok(ids)
    }

    fn add_block_with_parts(
        &self,
        name: &str,
        layer: GUID,
        action: FWP_ACTION_TYPE,
        weight: u8,
        conditions: &[FWPM_FILTER_CONDITION0],
    ) -> Result<u64, EnforceError> {
        let wide_name = HSTRING::from(name);
        // `conditions` is read by the engine during the call; the mutable copy just
        // satisfies the API's `*mut` parameter.
        let mut conditions = conditions.to_vec();
        let filter = FWPM_FILTER0 {
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(wide_name.as_ptr() as *mut u16),
                description: PWSTR::null(),
            },
            flags: FWPM_FILTER_FLAG_PERSISTENT,
            providerKey: &PROVIDER_KEY as *const GUID as *mut GUID,
            layerKey: layer,
            subLayerKey: SUBLAYER_KEY,
            weight: FWP_VALUE0 {
                r#type: FWP_UINT8,
                Anonymous: FWP_VALUE0_0 { uint8: weight },
            },
            numFilterConditions: conditions.len() as u32,
            filterCondition: if conditions.is_empty() {
                ptr::null_mut()
            } else {
                conditions.as_mut_ptr()
            },
            action: FWPM_ACTION0 {
                r#type: action,
                Anonymous: FWPM_ACTION0_0 {
                    filterType: GUID::from_u128(0),
                },
            },
            Anonymous: FWPM_FILTER0_0 { rawContext: 0 },
            ..Default::default()
        };
        let mut id: u64 = 0;
        let rc = unsafe { FwpmFilterAdd0(self.engine, &filter, None, Some(&mut id)) };
        if rc != 0 {
            return Err(EnforceError::Failed(format!(
                "could not add the WFP filter {name} on layer {}: {}",
                layer_name(layer),
                error_text(rc)
            )));
        }
        Ok(id)
    }
}

impl Drop for WfpSession {
    fn drop(&mut self) {
        if !self.engine.0.is_null() {
            unsafe { FwpmEngineClose0(self.engine) };
        }
    }
}

/// `ERROR_FILE_NOT_FOUND`, returned by `FwpmGetAppIdFromFileName0` for a path that
/// does not exist yet.
const ERROR_FILE_NOT_FOUND: u32 = 2;

struct FilterSpec<'a> {
    name: &'a str,
    layer: GUID,
    action: FWP_ACTION_TYPE,
    weight: u8,
    conditions: Vec<FWPM_FILTER_CONDITION0>,
}

fn make_condition(
    field: GUID,
    match_type: windows::Win32::NetworkManagement::WindowsFilteringPlatform::FWP_MATCH_TYPE,
    value_type: windows::Win32::NetworkManagement::WindowsFilteringPlatform::FWP_DATA_TYPE,
    value: FWP_CONDITION_VALUE0_0,
) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: match_type,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: value_type,
            Anonymous: value,
        },
    }
}

/// Turn an enumerated filter into [`OurFilter`] when it carries our provider key.
fn classify(filter: &FWPM_FILTER0) -> Option<OurFilter> {
    if filter.providerKey.is_null() || unsafe { *filter.providerKey } != PROVIDER_KEY {
        return None;
    }
    let name = read_name(filter.displayData.name);
    let kind = if let Some(path) = name.strip_prefix(NAME_IMAGE_PREFIX) {
        OurFilterKind::Image(path.to_string())
    } else if name == NAME_GLOBAL_LOOPBACK {
        OurFilterKind::LoopbackPermit
    } else {
        OurFilterKind::Global
    };
    Some(OurFilter {
        id: filter.filterId,
        kind,
    })
}

fn read_name(name: PWSTR) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: the engine guarantees a NUL-terminated wide string for filters it
    // returned from `FwpmFilterEnum0`.
    let wide = unsafe { name.as_wide() };
    String::from_utf16_lossy(wide)
}

fn layer_name(layer: GUID) -> &'static str {
    if layer == FWPM_LAYER_ALE_AUTH_CONNECT_V4 {
        "ALE_AUTH_CONNECT_V4"
    } else if layer == FWPM_LAYER_ALE_AUTH_CONNECT_V6 {
        "ALE_AUTH_CONNECT_V6"
    } else if layer == FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4 {
        "ALE_AUTH_RECV_ACCEPT_V4"
    } else {
        "ALE_AUTH_RECV_ACCEPT_V6"
    }
}

/// `0x%08X (message)` for a Win32/WFP return code.
fn error_text(rc: u32) -> String {
    if rc == 0 {
        return "ok".to_string();
    }
    let error = windows::core::Error::from_hresult(windows::core::HRESULT(rc as i32));
    format!("0x{rc:08X} ({error})")
}

/// Group enumerated ids by image path, plus the ids that make up the global pair.
pub fn group_enumerated(
    existing: &[OurFilter],
) -> (HashMap<String, Vec<u64>>, Vec<u64>) {
    let mut images: HashMap<String, Vec<u64>> = HashMap::new();
    let mut global = Vec::new();
    for filter in existing {
        match &filter.kind {
            OurFilterKind::Image(path) => images.entry(path.clone()).or_default().push(filter.id),
            OurFilterKind::Global | OurFilterKind::LoopbackPermit => global.push(filter.id),
        }
    }
    (images, global)
}
