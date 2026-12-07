import "@fontsource/quicksand/500.css";
import "@fontsource/quicksand/600.css";
import "@fontsource/quicksand/700.css";
import { render } from "@epoch32/visage";
import { App } from "./App";

const root = document.getElementById("app");
if (root) {
  render(() => <App />, root);
}
