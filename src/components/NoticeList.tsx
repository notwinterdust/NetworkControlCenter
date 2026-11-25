import { For, Show } from "solid-js";

import { dismissNotice, notices } from "../stores/ui";

export function NoticeList() {
  return (
    <Show when={notices().length > 0}>
      <ul>
        <For each={notices()}>
          {(notice, index) => (
            <li>
              <span>
                {notice.level}: {notice.message}
              </span>{" "}
              <button type="button" onClick={() => dismissNotice(index())}>
                Dismiss
              </button>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}
