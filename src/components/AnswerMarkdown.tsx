import { memo, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";

import hljs from "highlight.js/lib/core";
import javascript from "highlight.js/lib/languages/javascript";
import typescript from "highlight.js/lib/languages/typescript";
import python from "highlight.js/lib/languages/python";
import java from "highlight.js/lib/languages/java";
import cpp from "highlight.js/lib/languages/cpp";
import c from "highlight.js/lib/languages/c";
import csharp from "highlight.js/lib/languages/csharp";
import go from "highlight.js/lib/languages/go";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import bash from "highlight.js/lib/languages/bash";
import json from "highlight.js/lib/languages/json";
import xml from "highlight.js/lib/languages/xml";
import css from "highlight.js/lib/languages/css";

for (const [name, grammar] of Object.entries({ javascript, typescript, python, java, cpp, c, csharp, go, rust, sql, bash, json, xml, css })) {
  hljs.registerLanguage(name, grammar);
}

interface AnswerMarkdownProps {
  text: string;
  completed: boolean;
  questionId: string;
  attemptId: string;
  onUseCode?: (
    questionId: string,
    attemptId: string,
    blockIndex: number,
    language: string | null,
    code: string,
  ) => void;
}

type MarkdownBlock =
  | { type: "heading"; level: number; text: string }
  | { type: "paragraph"; text: string }
  | { type: "list"; ordered: boolean; items: string[] }
  | { type: "quote"; text: string }
  | { type: "divider" }
  | {
      type: "code";
      language: string | null;
      code: string;
      closed: boolean;
      blockIndex: number;
    };

const MAX_RENDERED_BLOCKS = 300;
const MAX_INLINE_RENDER_CHARS = 16000;

function splitLines(text: string): string[] {
  const lines: string[] = [];
  let start = 0;
  for (let index = 0; index < text.length; index += 1) {
    if (text[index] === "\n") {
      let line = text.slice(start, index);
      if (line.endsWith("\r")) {
        line = line.slice(0, -1);
      }
      lines.push(line);
      start = index + 1;
    }
  }
  if (start < text.length) {
    let line = text.slice(start);
    if (line.endsWith("\r")) {
      line = line.slice(0, -1);
    }
    lines.push(line);
  }
  return lines;
}

function parseBlocks(text: string): MarkdownBlock[] {
  const lines = splitLines(text);
  const blocks: MarkdownBlock[] = [];
  let blockIndex = 0;
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    const trimmedStart = line.trimStart();
    if (trimmedStart.startsWith("```")) {
      const info = trimmedStart.replace(/^`+/, "").trim();
      const language = info.split(/\s+/)[0] ?? null;
      const thisBlockIndex = blockIndex;
      blockIndex += 1;
      index += 1;
      const codeLines: string[] = [];
      let closed = false;
      while (index < lines.length) {
        if (lines[index].trimStart().startsWith("```")) {
          closed = true;
          index += 1;
          break;
        }
        codeLines.push(lines[index]);
        index += 1;
      }
      blocks.push({
        type: "code",
        language: language && language.length > 0 ? language : null,
        code: codeLines.join("\n"),
        closed,
        blockIndex: thisBlockIndex,
      });
      continue;
    }
    if (line.trim().length === 0) {
      index += 1;
      continue;
    }
    const headingMatch = line.match(/^\s{0,3}(#{1,6})\s+(.*)$/);
    if (headingMatch) {
      blocks.push({
        type: "heading",
        level: headingMatch[1].length,
        text: headingMatch[2].trim(),
      });
      index += 1;
      continue;
    }
    if (/^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/.test(line)) {
      blocks.push({ type: "divider" });
      index += 1;
      continue;
    }
    if (/^\s{0,3}>\s?/.test(line)) {
      const quoteLines: string[] = [];
      while (index < lines.length && /^\s{0,3}>\s?/.test(lines[index])) {
        quoteLines.push(lines[index].replace(/^\s{0,3}>\s?/, ""));
        index += 1;
      }
      blocks.push({ type: "quote", text: quoteLines.join("\n") });
      continue;
    }
    const listMatch = line.match(/^(\s*)([-*+]|\d+\.)\s+(.*)$/);
    if (listMatch) {
      const ordered = /\d+\./.test(listMatch[2]);
      const items: string[] = [];
      while (index < lines.length) {
        const current = lines[index].match(/^(\s*)([-*+]|\d+\.)\s+(.*)$/);
        if (!current) {
          break;
        }
        if (/\d+\./.test(current[2]) !== ordered) {
          break;
        }
        items.push(current[3]);
        index += 1;
      }
      blocks.push({ type: "list", ordered, items });
      continue;
    }
    const paragraphLines: string[] = [];
    while (index < lines.length) {
      const current = lines[index];
      if (current.trim().length === 0) {
        break;
      }
      if (
        current.trimStart().startsWith("```") ||
        /^\s{0,3}#{1,6}\s+/.test(current) ||
        /^\s{0,3}>\s?/.test(current) ||
        /^\s*([-*+]|\d+\.)\s+/.test(current) ||
        /^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/.test(current)
      ) {
        break;
      }
      paragraphLines.push(current);
      index += 1;
    }
    if (paragraphLines.length > 0) {
      blocks.push({ type: "paragraph", text: paragraphLines.join("\n") });
    } else {
      index += 1;
    }
  }
  return blocks;
}

interface InlineBudget {
  remaining: number;
}

function renderInline(
  text: string,
  keyPrefix: string,
  budget: InlineBudget,
): ReactNode[] {
  if (budget.remaining <= 0) {
    return ["…"];
  }
  const nodes: ReactNode[] = [];
  let plain = "";
  let key = 0;
  const pushPlain = () => {
    if (plain.length > 0) {
      nodes.push(plain);
      plain = "";
    }
  };
  const pushNode = (node: ReactNode) => {
    pushPlain();
    if (budget.remaining > 0) {
      budget.remaining -= 1;
      nodes.push(node);
    }
  };
  let index = 0;
  while (index < text.length) {
    const character = text[index];
    if (character === "\n") {
      pushNode(<br key={`${keyPrefix}-br-${key}`} />);
      key += 1;
      index += 1;
      continue;
    }
    if (character === "!" && text[index + 1] === "[") {
      const closeLabel = text.indexOf("](", index + 2);
      if (closeLabel > 0) {
        const closeUrl = text.indexOf(")", closeLabel + 2);
        if (closeUrl > 0) {
          const alt = text.slice(index + 2, closeLabel);
          pushNode(
            <span key={`${keyPrefix}-image-${key}`} className="md-suppressed">
              [image omitted: {alt || "remote image"}]
            </span>,
          );
          key += 1;
          index = closeUrl + 1;
          continue;
        }
      }
    }
    if (character === "[") {
      const closeLabel = text.indexOf("](", index + 1);
      if (closeLabel > 0) {
        const closeUrl = text.indexOf(")", closeLabel + 2);
        if (closeUrl > 0) {
          const label = text.slice(index + 1, closeLabel);
          const inner = renderInline(label, `${keyPrefix}-link-${key}`, budget);
          pushNode(
            <span key={`${keyPrefix}-link-${key}`} className="md-link-text">
              {inner}
            </span>,
          );
          key += 1;
          index = closeUrl + 1;
          continue;
        }
      }
    }
    if (character === "`") {
      let run = 1;
      while (text[index + run] === "`") {
        run += 1;
      }
      const marker = "`".repeat(run);
      const closing = text.indexOf(marker, index + run);
      if (closing >= index + run) {
        const code = text.slice(index + run, closing);
        pushNode(
          <code key={`${keyPrefix}-code-${key}`} className="md-inline-code">
            {code}
          </code>,
        );
        key += 1;
        index = closing + run;
        continue;
      }
    }
    if (character === "*" && text[index + 1] === "*") {
      const closing = text.indexOf("**", index + 2);
      if (closing > index + 2) {
        const innerText = text.slice(index + 2, closing);
        const inner = renderInline(innerText, `${keyPrefix}-strong-${key}`, budget);
        pushNode(<strong key={`${keyPrefix}-strong-${key}`}>{inner}</strong>);
        key += 1;
        index = closing + 2;
        continue;
      }
    }
    if (character === "*") {
      const next = text[index + 1];
      if (next && next !== " " && next !== character) {
        const closing = text.indexOf("*", index + 2);
        if (closing > index + 2) {
          const innerText = text.slice(index + 1, closing);
          const inner = renderInline(innerText, `${keyPrefix}-em-${key}`, budget);
          pushNode(<em key={`${keyPrefix}-em-${key}`}>{inner}</em>);
          key += 1;
          index = closing + 1;
          continue;
        }
      }
    }
    plain += character;
    index += 1;
  }
  pushPlain();
  return nodes;
}

async function copyToClipboard(value: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch {
    // Fall through to the local selection fallback.
  }
  try {
    const area = document.createElement("textarea");
    area.value = value;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.left = "-9999px";
    area.style.top = "0";
    document.body.appendChild(area);
    area.focus();
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

interface CodeBlockProps {
  language: string | null;
  code: string;
  closed: boolean;
  completed: boolean;
  blockIndex: number;
  questionId: string;
  attemptId: string;
  onUseCode?: AnswerMarkdownProps["onUseCode"];
}

function CodeBlock({
  language,
  code,
  closed,
  completed,
  blockIndex,
  questionId,
  attemptId,
  onUseCode,
}: CodeBlockProps) {
  const highlighted = useMemo(() => {
    if (!closed || !language || code.length > 32000 || !hljs.getLanguage(language)) return null;
    return hljs.highlight(code, { language, ignoreIllegals: true }).value;
  }, [closed, language, code]);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const handleCopy = () => {
    void copyToClipboard(code).then((ok) => {
      setCopyState(ok ? "copied" : "failed");
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => {
        setCopyState("idle");
        timerRef.current = null;
      }, 1500);
    });
  };

  const handleUse = () => {
    if (onUseCode) {
      onUseCode(questionId, attemptId, blockIndex, language, code);
    }
  };

  return (
    <div className="code-block">
      <div className="code-block-header">
        <span className="code-language">
          {language ?? "code"}
          {!closed ? " · partial" : ""}
        </span>
        <div className="code-block-actions">
          <button type="button" className="text-button code-button" onClick={handleCopy}>
            {copyState === "copied"
              ? "Copied"
              : copyState === "failed"
                ? "Copy failed"
                : "Copy"}
          </button>
          {completed && closed && onUseCode ? (
            <button type="button" className="text-button code-button" onClick={handleUse}>
              Use this code
            </button>
          ) : null}
        </div>
      </div>
      <pre className="code-block-pre">
        {highlighted === null ? <code>{code}</code> : (
          <code dangerouslySetInnerHTML={{ __html: highlighted }} />
        )}
      </pre>
    </div>
  );
}

function AnswerMarkdownImpl({
  text,
  completed,
  questionId,
  attemptId,
  onUseCode,
}: AnswerMarkdownProps) {
  const blocks = useMemo(() => parseBlocks(text), [text]);
  const shownBlocks = blocks.slice(0, MAX_RENDERED_BLOCKS);
  const truncatedBlocks = blocks.length > MAX_RENDERED_BLOCKS;
  return (
    <div className="answer-markdown">
      {shownBlocks.map((block, index) => {
        if (block.type === "code") {
          return (
            <CodeBlock
              key={`code-${block.blockIndex}-${index}`}
              language={block.language}
              code={block.code}
              closed={block.closed}
              completed={completed}
              blockIndex={block.blockIndex}
              questionId={questionId}
              attemptId={attemptId}
              onUseCode={onUseCode}
            />
          );
        }
        if (block.type === "divider") {
          return <hr key={`divider-${index}`} className="md-divider" />;
        }
        if (block.type === "heading") {
          const budget: InlineBudget = { remaining: 800 };
          const content = renderInline(
            block.text.slice(0, MAX_INLINE_RENDER_CHARS),
            `h-${index}`,
            budget,
          );
          if (block.level <= 2) {
            return (
              <h3 key={`heading-${index}`} className="md-heading">
                {content}
              </h3>
            );
          }
          return (
            <h4 key={`heading-${index}`} className="md-heading md-heading-small">
              {content}
            </h4>
          );
        }
        if (block.type === "quote") {
          const budget: InlineBudget = { remaining: 800 };
          return (
            <blockquote key={`quote-${index}`} className="md-quote">
              {renderInline(
                block.text.slice(0, MAX_INLINE_RENDER_CHARS),
                `q-${index}`,
                budget,
              )}
            </blockquote>
          );
        }
        if (block.type === "list") {
          const budget: InlineBudget = { remaining: 1200 };
          const items = block.items.map((item, itemIndex) => (
            <li key={`li-${index}-${itemIndex}`}>
              {renderInline(
                item.slice(0, MAX_INLINE_RENDER_CHARS),
                `li-${index}-${itemIndex}`,
                budget,
              )}
            </li>
          ));
          if (block.ordered) {
            return (
              <ol key={`list-${index}`} className="md-list">
                {items}
              </ol>
            );
          }
          return (
            <ul key={`list-${index}`} className="md-list">
              {items}
            </ul>
          );
        }
        const budget: InlineBudget = { remaining: 1200 };
        const content = renderInline(
          block.text.slice(0, MAX_INLINE_RENDER_CHARS),
          `p-${index}`,
          budget,
        );
        return (
          <p key={`p-${index}`} className="md-paragraph">
            {content}
            {block.text.length > MAX_INLINE_RENDER_CHARS || budget.remaining <= 0 ? (
              <span className="md-truncated"> [rendering capped]</span>
            ) : null}
          </p>
        );
      })}
      {truncatedBlocks ? (
        <p className="md-truncated">
          [Rendered output capped; the complete answer remains in session memory.]
        </p>
      ) : null}
    </div>
  );
}

export const AnswerMarkdown = memo(AnswerMarkdownImpl);
