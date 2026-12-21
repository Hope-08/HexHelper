import "./styles.css";
import { mountChampSelectHudWindow } from "./champ_select_hud";
import { mountControlWindow } from "./control";
import { requireElement } from "./dom";
import { mountHudWindow } from "./hud";
import { mountItemHudWindow } from "./item_hud";

async function boot(): Promise<void> {
  const root = requireElement<HTMLDivElement>("#app");
  if (window.location.hash === "#hud") {
    await mountHudWindow(root);
  } else if (window.location.hash === "#items") {
    await mountItemHudWindow(root);
  } else if (window.location.hash === "#champ-select") {
    await mountChampSelectHudWindow(root);
  } else {
    await mountControlWindow(root);
  }
}

void boot();
