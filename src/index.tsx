/* @refresh reload */
import { render } from "solid-js/web";

import "./index.css";
import App from "./App";
import { startListening } from "./api/events";

async function bootstrap(): Promise<void> {
  await startListening();
  render(() => <App />, document.getElementById("root") as HTMLElement);
}

void bootstrap();
