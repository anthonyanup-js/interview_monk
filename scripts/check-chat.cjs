// Render the real chat without a webview and verify its native command boundary.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const React = require("react");
const runtime = require("react/jsx-runtime");
const { renderToStaticMarkup } = require("react-dom/server");
const ts = require("typescript");
const calls = [];
const buttons = new Map();
function capture(render) {
  return (tag, props, key) => {
    if (tag === "button") buttons.set(props["aria-label"] || props.children, props);
    return render(tag, props, key);
  };
}
function component(name) {
  const source = fs.readFileSync("src/components/" + name + ".tsx", "utf8");
  const compiled = ts.transpileModule(source, {
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      jsx: ts.JsxEmit.ReactJSX,
      module: ts.ModuleKind.CommonJS,
      esModuleInterop: true,
    },
  });
  const out = {};
  const load = (id) => {
    if (id === "react/jsx-runtime") return {
      ...runtime, jsx: capture(runtime.jsx), jsxs: capture(runtime.jsxs),
    };
    if (id === "@tauri-apps/api/core") return { invoke: async (...args) => calls.push(args) };
    if (id === "./AnswerMarkdown") return component("AnswerMarkdown");
    return require(id);
  };
  new Function("require", "exports", compiled.outputText)(load, out);
  return out;
}

const { SessionWorkspace } = component("SessionWorkspace");
for (const selectedSourceId of ["speaker", "microphone"]) {
  buttons.clear();
  const initialSnapshot = {
    sessionId: 77, revision: 2, activeAttemptId: "A9", model: { id: "test" }, screenshot: null,
    listening: {
      selectedSourceId, deepgramConfigured: true, state: "listening",
      automation: { autoSend: true },
      drafts: ["hello", "thanks"].map((text, id) => ({
        text, id: String(id), detectedRoute: "final_transcript",
      })),
    },
    questions: [{
      id: "Q1", text: "Example", attempts: [{
        id: "A1", status: "completed", text: "```python\nprint('<script>')\n```",
        timing: { firstVisibleTextMs: 630, firstVisibleReceivedAtSessionMs: 2400,
          estimatedLastWordEndSessionMs: 1200 },
      }],
    }],
  };
  const html = renderToStaticMarkup(React.createElement(SessionWorkspace, { initialSnapshot, onSessionEnded: () => {} }));
  for (const label of ["2 queued", "Auto-send on", "0.63 s", "1.20 s", "hljs-string", "Copy"]) {
    assert.ok(html.includes(label), label);
  }
  assert.ok(!html.includes("<script>"));
  assert.match(html, /<select[^>]+aria-label="Answer model"/);
  assert.match(html, /class="chat-input-box".*?<textarea[^>]*rows="1".*?aria-label="Screenshot".*?End session.*?aria-label="Audio source".*?aria-label="Cancel answer"/s);
  assert.ok(!html.includes('aria-label="Send"'));
  const idle = renderToStaticMarkup(React.createElement(SessionWorkspace, {
    initialSnapshot: { ...initialSnapshot, activeAttemptId: null }, onSessionEnded: () => {},
  }));
  assert.ok(idle.includes("End session"));
  assert.ok(idle.includes('aria-label="Send"') && !idle.includes('aria-label="Cancel answer"'));
  for (const [label, command, args] of [
    ["Answer next: thanks", "prioritize_transcript", { draftId: "1", baseRevision: 2 }],
    ["Remove: hello", "clear_speech_draft", { draftId: "0", baseRevision: 2 }],
    ["End session", "end_session", {}],
    ["Cancel answer", "abort_answer", { attemptId: "A9" }],
  ]) {
    const button = buttons.get(label);
    assert.ok(button && !button.disabled, label);
    button.onClick();
    assert.deepEqual(calls.pop(), [command, { sessionId: 77, ...args }]);
  }
  console.log(selectedSourceId + " chat rendering and button dispatch passed");
}
