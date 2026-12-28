import { createRoot } from "react-dom/client";
import "./style.css";
import "./cluster.css";
import { ClusterWorkbench } from "./ClusterWorkbench";

const root = createRoot(document.getElementById("root")!);
function start() {
  root.render(<ClusterWorkbench key={crypto.randomUUID()} />);
}
start();
// A restored bfcache page must reconnect before showing protected data.
window.addEventListener("pageshow", (event) => {
  if (event.persisted) start();
});
