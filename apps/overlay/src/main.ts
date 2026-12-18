import "./styles.css";
import { mountControlWindow } from "./control";
import { requireElement } from "./dom";
import { mountHudWindow } from "./hud";

async function boot(): Promise<void> {
  const root = requireElement<HTMLDivElement>("#app");
  if (window.location.hash === "#hud") {
    await mountHudWindow(root);
  } else {
    await mountControlWindow(root);
  }
}

void boot();
