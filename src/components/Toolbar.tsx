import { FilterInput } from "./FilterInput";
import { GlobalToggle } from "./GlobalToggle";
import { InterfaceSelect } from "./InterfaceSelect";

export function Toolbar() {
  return (
    <div class="toolbar">
      <FilterInput />
      <InterfaceSelect />
      <GlobalToggle />
    </div>
  );
}
