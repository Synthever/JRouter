// Workload for `rust-anything profile|go`: drives the gateway's real hot path —
// request format translation — over every source/target pair the registry serves.
// Usage: node scripts/bench-translator.mjs [seconds]
import { translateRequest } from "../open-sse/translator/index.js";
import { FORMATS } from "../open-sse/translator/formats.js";

const SECONDS = Number(process.argv[2] || 12);

const tools = [
  {
    type: "function",
    function: {
      name: "search_docs",
      description: "Search the documentation index",
      parameters: {
        type: "object",
        properties: {
          query: { type: "string", description: "search terms" },
          limit: { type: "integer", minimum: 1, maximum: 50 },
        },
        required: ["query"],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "read_file",
      description: "Read a file from the workspace",
      parameters: {
        type: "object",
        properties: { path: { type: "string" }, offset: { type: "integer" } },
        required: ["path"],
      },
    },
  },
];

// A long, realistic agent conversation: text, an image part, parallel tool
// calls, tool results, a thinking block and a trailing user turn.
function openaiBody() {
  const messages = [
    { role: "system", content: "You are a helpful coding agent. Answer briefly." },
    {
      role: "user",
      content: [
        { type: "text", text: "Look at this screenshot and find the failing assertion." },
        { type: "image_url", image_url: { url: "data:image/png;base64,iVBORw0KGgo=" } },
      ],
    },
    {
      role: "assistant",
      content: "I will search the docs first.",
      reasoning_content: "The user pasted a screenshot; search for the assertion text.",
    },
    {
      role: "assistant",
      content: null,
      tool_calls: [
        { id: "call_1", type: "function", function: { name: "search_docs", arguments: '{"query":"failing assertion","limit":5}' } },
        { id: "call_2", type: "function", function: { name: "read_file", arguments: '{"path":"tests/unit/translator-custom-prefix.test.js"}' } },
      ],
    },
    { role: "tool", tool_call_id: "call_1", content: "3 results: translator tests, golden tests" },
    { role: "tool", tool_call_id: "call_2", content: "expect(translateRequest(...)).toEqual({ ... })" },
  ];
  for (let i = 0; i < 8; i++) {
    messages.push({ role: "user", content: `Follow-up ${i}: explain the diff in two sentences.` });
    messages.push({ role: "assistant", content: `Answer ${i}: the translator drops the tool name on the second turn.` });
  }
  messages.push({ role: "user", content: "Now give me the minimal patch." });
  return {
    model: "gpt-5.1",
    stream: true,
    temperature: 0.3,
    max_tokens: 2048,
    tools,
    tool_choice: "auto",
    messages,
  };
}

function claudeBody() {
  const b = openaiBody();
  return {
    model: "claude-sonnet-4.5",
    max_tokens: 2048,
    stream: true,
    system: "You are a helpful coding agent.",
    tools: tools.map((t) => ({
      name: t.function.name,
      description: t.function.description,
      input_schema: t.function.parameters,
    })),
    messages: b.messages
      .filter((m) => m.role !== "system")
      .map((m) => ({ role: m.role === "assistant" ? "assistant" : "user", content: m.content ?? "…" })),
  };
}

function geminiBody() {
  const b = openaiBody();
  return {
    model: "gemini-3-pro",
    stream: true,
    generationConfig: { temperature: 0.3, maxOutputTokens: 2048 },
    contents: b.messages
      .filter((m) => m.role !== "system")
      .map((m) => ({
        role: m.role === "assistant" ? "model" : "user",
        parts: [{ text: typeof m.content === "string" ? m.content : JSON.stringify(m.content) }],
      })),
  };
}

const pairs = [];
for (const src of [FORMATS.OPENAI, FORMATS.CLAUDE, FORMATS.GEMINI]) {
  for (const tgt of Object.values(FORMATS)) {
    if (tgt === src) continue;
    pairs.push({ src, tgt });
  }
}

const sources = { [FORMATS.OPENAI]: openaiBody(), [FORMATS.CLAUDE]: claudeBody(), [FORMATS.GEMINI]: geminiBody() };
const template = JSON.stringify(sources);

let iterations = 0;
let calls = 0;
const deadline = Date.now() + SECONDS * 1000;
do {
  const bodies = JSON.parse(template);
  for (const { src, tgt } of pairs) {
    try {
      translateRequest(src, tgt, "gpt-5.1", bodies[src], true, null, null, null, [], null, null);
      calls++;
    } catch {
      // a pair the registry does not serve: not this workload's concern
    }
  }
  iterations++;
} while (Date.now() < deadline);

console.log(JSON.stringify({ iterations, translations: calls, pairs: pairs.length, seconds: SECONDS }));
