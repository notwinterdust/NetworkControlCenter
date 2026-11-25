import { FilterInput } from "./FilterInput";
import { GlobalToggle } from "./GlobalToggle";
import { InterfaceSelect } from "./InterfaceSelect";

export function Toolbar() {
  return (
    <section>
      <FilterInput />
      <InterfaceSelect />
      <GlobalToggle />
    </section>
  );
}
