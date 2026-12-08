import { useEffect, useMemo, useState } from "react";
import { isCallError } from "mygo-runtime";
import { Hub, type Tool } from "../mygo";

type JsonObject = Record<string, unknown>;
type FieldSchema = {
  type?: string;
  title?: string;
  description?: string;
  enum?: unknown[];
  default?: unknown;
};
type ObjectSchema = {
  type?: string;
  properties?: Record<string, FieldSchema>;
  required?: string[];
};

function isObject(value: unknown): value is JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function objectSchema(value: unknown): ObjectSchema | null {
  if (!isObject(value) || (value.type !== "object" && !isObject(value.properties))) return null;
  return value as ObjectSchema;
}

function initialValues(schema: ObjectSchema | null): Record<string, string> {
  const values: Record<string, string> = {};
  for (const [name, field] of Object.entries(schema?.properties ?? {})) {
    if (field.default !== undefined) {
      values[name] = typeof field.default === "string" ? field.default : JSON.stringify(field.default);
    } else if (field.type === "boolean") {
      values[name] = "false";
    } else {
      values[name] = "";
    }
  }
  return values;
}

function schemaType(field: FieldSchema): string {
  if (field.enum) return "enum";
  return field.type ?? "json";
}

function buildArguments(schema: ObjectSchema | null, values: Record<string, string>, raw: string): JsonObject {
  if (!schema) {
    if (!raw.trim()) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!isObject(parsed)) throw new Error("工具参数必须是 JSON 对象");
    return parsed;
  }
  const args: JsonObject = {};
  for (const [name, field] of Object.entries(schema.properties ?? {})) {
    const value = values[name] ?? "";
    const required = schema.required?.includes(name) ?? false;
    if (!value.trim() && !required && field.type !== "boolean") continue;
    if (!value.trim() && required) throw new Error(`缺少必填参数：${name}`);
    switch (schemaType(field)) {
      case "boolean":
        args[name] = value === "true";
        break;
      case "integer":
      case "number": {
        const number = Number(value);
        if (!Number.isFinite(number)) throw new Error(`参数 ${name} 必须是数字`);
        args[name] = number;
        break;
      }
      case "array":
      case "object":
      case "json": {
        try {
          args[name] = JSON.parse(value);
        } catch {
          throw new Error(`参数 ${name} 必须是有效 JSON`);
        }
        break;
      }
      default:
        args[name] = value;
    }
  }
  return args;
}

export default function Tools({ ready }: { ready: boolean }) {
  const [tools, setTools] = useState<Tool[]>([]);
  const [selectedName, setSelectedName] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const [rawArguments, setRawArguments] = useState("{}");
  const [error, setError] = useState("");
  const [result, setResult] = useState("");
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!ready) {
      setTools([]);
      setSelectedName("");
      return;
    }
    let alive = true;
    setError("");
    Hub.tools()
      .then((list) => {
        if (!alive) return;
        setTools(list);
        setSelectedName((current) => current || list[0]?.name || "");
      })
      .catch((err) => alive && setError(isCallError(err) ? err.message : String(err)));
    return () => {
      alive = false;
    };
  }, [ready]);

  const selected = tools.find((tool) => tool.name === selectedName);
  const schema = useMemo(() => objectSchema(selected?.inputSchema), [selected]);

  useEffect(() => {
    setValues(initialValues(schema));
    setRawArguments("{}");
    setResult("");
    setError("");
  }, [schema, selectedName]);

  async function callSelected() {
    if (!selected) return;
    setError("");
    setResult("");
    try {
      const args = buildArguments(schema, values, rawArguments);
      if (selected.annotations?.destructiveHint && !window.confirm(`确认调用危险工具 ${selected.name}？\n\n${JSON.stringify(args, null, 2)}`)) return;
      setLoading(true);
      const response = await Hub.callTool(selected.name, JSON.stringify(args));
      setResult(response?.structured || JSON.stringify(response?.content ?? [], null, 2));
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  if (!ready) return <p className="p-4 text-sm text-neutral-500">MCP 服务未就绪。</p>;
  if (error && tools.length === 0) return <p className="p-4 text-sm text-red-600 dark:text-red-400">{error}</p>;

  return (
    <section className="grid min-h-0 gap-4 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60 lg:grid-cols-[minmax(14rem,0.8fr)_minmax(0,1.5fr)]">
      <div>
        <h2 className="mb-2 text-sm font-semibold">{tools.length} 个工具</h2>
        <select className="mb-3 w-full rounded-lg border border-black/10 bg-white/70 p-2 text-sm dark:border-white/10 dark:bg-neutral-950/50" value={selectedName} onChange={(event) => setSelectedName(event.target.value)}>
          {tools.map((tool) => <option key={tool.name} value={tool.name}>{tool.name}</option>)}
        </select>
        <div className="space-y-2 text-sm text-neutral-600 dark:text-neutral-300">
          <p>{selected?.description}</p>
          {selected?.annotations?.destructiveHint && <p className="text-red-600 dark:text-red-400">此工具标记为破坏性操作，调用前需要确认。</p>}
        </div>
      </div>
      <div className="min-w-0 space-y-3">
        {selected && schema ? Object.entries(schema.properties ?? {}).map(([name, field]) => {
          const type = schemaType(field);
          const required = schema.required?.includes(name) ?? false;
          return <label key={name} className="block text-sm">
            <span className="mb-1 block font-medium">{name}{required ? " *" : ""}</span>
            {field.description && <span className="mb-1 block text-xs text-neutral-500">{field.description}</span>}
            {type === "enum" ? <select className="w-full rounded-lg border border-black/10 bg-white/70 p-2 dark:border-white/10 dark:bg-neutral-950/50" value={values[name] ?? ""} onChange={(event) => setValues({ ...values, [name]: event.target.value })}><option value="">请选择</option>{field.enum?.map((item) => <option key={String(item)} value={String(item)}>{String(item)}</option>)}</select>
              : type === "boolean" ? <input type="checkbox" checked={values[name] === "true"} onChange={(event) => setValues({ ...values, [name]: String(event.target.checked) })} />
              : <input className="w-full rounded-lg border border-black/10 bg-white/70 p-2 dark:border-white/10 dark:bg-neutral-950/50" type={type === "number" || type === "integer" ? "number" : "text"} value={values[name] ?? ""} onChange={(event) => setValues({ ...values, [name]: event.target.value })} />}
          </label>;
        }) : selected && <label className="block text-sm"><span className="mb-1 block font-medium">JSON 参数</span><textarea className="min-h-32 w-full rounded-lg border border-black/10 bg-white/70 p-2 font-mono text-xs dark:border-white/10 dark:bg-neutral-950/50" value={rawArguments} onChange={(event) => setRawArguments(event.target.value)} /></label>}
        {selected && <details><summary className="cursor-pointer text-xs text-neutral-500">查看 inputSchema</summary><pre className="mt-2 max-h-48 overflow-auto rounded-lg bg-black/5 p-2 text-xs dark:bg-white/5">{JSON.stringify(selected.inputSchema, null, 2)}</pre></details>}
        <button className="rounded-lg bg-blue-600 px-4 py-2 text-sm font-medium text-white disabled:opacity-50" disabled={!selected || loading} onClick={() => void callSelected()}>{loading ? "调用中…" : "调用工具"}</button>
        {error && <pre className="whitespace-pre-wrap rounded-lg bg-red-500/10 p-3 text-sm text-red-700 dark:text-red-300">{error}</pre>}
        {result && <pre className="max-h-72 overflow-auto whitespace-pre-wrap rounded-lg bg-black/5 p-3 font-mono text-xs dark:bg-white/5">{result}</pre>}
      </div>
    </section>
  );
}
