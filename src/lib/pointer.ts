import { getCurrentWindow } from "@tauri-apps/api/window";

// Windows leaves this window inactive for mouse clicks. Ask for keyboard
// focus only when the user explicitly chooses an editor or records a shortcut.
export function installPointerFocus() {
  if (!navigator.platform.startsWith("Win")) return;

  document.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || document.hasFocus() || !(event.target instanceof Element)) return;

    const target = event.target;
    const control = target.closest("input, textarea, [contenteditable=true], [data-keyboard-input]")
      ?? target.closest("label")?.control;
    if (control?.matches(
      "textarea:read-write, input:read-write, [contenteditable=true], [data-keyboard-input]:enabled",
    )) {
      void getCurrentWindow().setFocus().catch((error) => {
        console.warn("Could not focus the app for typing", error);
      });
    } else if (target.closest("button, [role=button]")) {
      // Suppress the browser's default focus transfer, preserving the click.
      event.preventDefault();
    }
  }, true);
}
