import { render } from "@epoch32/visage";
import { App } from "./App";

const root = document.getElementById("app");
if (root) {
  render(() => <App />, root);
}
