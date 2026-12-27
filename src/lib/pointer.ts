import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";

export function installPointerFocus() {
  if (!navigator.platform.startsWith("Win")) return;

  let interaction = 0;
  document.addEventListener("pointerdown", (event) => {
    const current = ++interaction;
    if (event.button !== 0 || !(event.target instanceof Element)) return;

    const target = event.target;
    const control = target.closest<HTMLElement>("input, textarea, [contenteditable=true], [data-keyboard-input]")
      ?? target.closest("label")?.control;
    if (!control?.matches(
      "textarea:read-write, input:read-write, [contenteditable=true], [data-keyboard-input]:enabled",
    )) return;

    // WebView2 can report document focus while another window owns keyboard input.
    // Activate both layers, preserving the native click's caret position.
    void (async () => {
      await getCurrentWindow().setFocus();
      if (current !== interaction || !control.isConnected) return;
      await getCurrentWebview().setFocus();
      if (current === interaction && control.isConnected && document.activeElement !== control) {
        control.focus({ preventScroll: true });
      }
    })().catch((error) => console.warn("Could not focus the app for typing", error));
  }, true);

  document.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || document.hasFocus() || !(event.target instanceof Element)) return;
    if (event.target.closest("button:not([data-keyboard-input]), [role=button]")) {
      event.preventDefault();
    }
  }, true);
}
