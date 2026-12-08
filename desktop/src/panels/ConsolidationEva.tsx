import { useCallback, useState } from "react";
import { isCallError } from "mygo-runtime";
import { Hub } from "../mygo";

type Json = Record<string, any>;

function parse(raw?: string): Json {
  if (!raw) return {};
  try {
    const value: unknown = JSON.parse(raw);
    return value && typeof value === "object" ? value as Json : {};
  } catch {
    return { raw };
  }
}

function pretty(value: unknown): string {
  return JSON.stringify(value, null, 2);
}

export default function ConsolidationEva({ ready }: { ready: boolean }) {
  const [namespace, setNamespace] = useState("");
  const [proposals, setProposals] = useState<Json[]>([]);
  const [stats, setStats] = useState<Json>({});
  const [eva, setEva] = useState<Json>({});
  const [selected, setSelected] = useState<Json | null>(null);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [loading, setLoading] = useState(false);

  const call = useCallback(async (name: string, args: Json): Promise<Json> => {
    const result = await Hub.callTool(name, JSON.stringify(args));
    return parse(result?.structured);
  }, []);

  async function loadConsolidation() {
    if (!namespace.trim()) {
      setError("请输入命名空间。");
      return;
    }
    setLoading(true);
    setError("");
    try {
      const [list, health] = await Promise.all([
        call("memory_integration_list", { namespace: namespace.trim() }),
        call("memory_consolidation_stats", { namespace: namespace.trim() }),
      ]);
      setProposals(Array.isArray(list.proposals) ? list.proposals : []);
      setStats(health);
      setMessage("");
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  async function scan() {
    if (!namespace.trim()) return setError("请输入命名空间。");
    setLoading(true);
    setError("");
    try {
      const result = await call("memory_integrate_scan", { namespace: namespace.trim(), dry_run: true });
      setMessage(pretty(result));
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  async function resolve(action: "merge" | "dismiss") {
    const id = String(selected?.id ?? selected?.proposal_id ?? "");
    if (!id) return setError("提案缺少 proposal id。");
    if (!window.confirm(action === "merge" ? "确认合并此整合提案？" : "确认 dismiss 此整合提案？")) return;
    setLoading(true);
    setError("");
    try {
      const result = await call("memory_integration_resolve", { proposal_id: id, action });
      setMessage(pretty(result));
      setSelected(null);
      await loadConsolidation();
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  async function loadEva() {
    setLoading(true);
    setError("");
    try {
      const [charter, tools] = await Promise.all([
        call("eva_charter_get", { target: "baseline" }),
        call("eva_tool_list", {}),
      ]);
      setEva({ charter, tools });
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  if (!ready) return <p className="p-4 text-sm text-neutral-500">本地 MCP 会话未就绪。</p>;

  return (
    <section className="grid min-h-0 gap-4 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60 lg:grid-cols-2">
      <div className="space-y-3">
        <h2 className="text-sm font-semibold">整合提案</h2>
        <div className="flex gap-2"><input className="min-w-0 flex-1 rounded-lg border bg-white/70 p-2 text-sm dark:bg-neutral-950/50" placeholder="命名空间" value={namespace} onChange={(event) => setNamespace(event.target.value)} /><button className="rounded-lg bg-blue-600 px-3 py-2 text-sm text-white" disabled={loading} onClick={() => void loadConsolidation()}>刷新</button></div>
        <div className="flex gap-2"><button className="rounded-lg border px-3 py-2 text-sm" disabled={loading} onClick={() => void scan()}>dry-run 扫描</button><span className="self-center text-xs text-neutral-500">默认 rules 模式，不会落提案</span></div>
        {stats && <pre className="max-h-40 overflow-auto rounded-lg bg-black/5 p-3 text-xs dark:bg-white/5">{pretty(stats)}</pre>}
        <div className="space-y-2">{proposals.length === 0 ? <p className="text-sm text-neutral-500">暂无 open 提案。</p> : proposals.map((proposal, index) => { const id = String(proposal.id ?? proposal.proposal_id ?? index); return <button key={id} className={`block w-full rounded-lg border p-2 text-left text-xs ${selected === proposal ? "border-blue-500 bg-blue-500/10" : "border-black/10 dark:border-white/10"}`} onClick={() => setSelected(proposal)}><span className="block font-mono">{id}</span><span>status: {String(proposal.status ?? "open")}</span><span className="block text-neutral-500">members: {Array.isArray(proposal.member_ids) ? proposal.member_ids.length : "?"} · similarity: {String(proposal.similarity ?? "?")}</span></button>; })}</div>
        {selected && <div className="rounded-lg border border-black/10 p-3 dark:border-white/10"><pre className="max-h-40 overflow-auto text-xs">{pretty(selected)}</pre><div className="mt-2 flex gap-2"><button className="rounded-lg bg-emerald-600 px-3 py-2 text-sm text-white" disabled={loading} onClick={() => void resolve("merge")}>merge</button><button className="rounded-lg border px-3 py-2 text-sm" disabled={loading} onClick={() => void resolve("dismiss")}>dismiss</button></div></div>}
      </div>
      <div className="space-y-3"><div className="flex items-center justify-between"><h2 className="text-sm font-semibold">Eva 评审只读摘要</h2><button className="rounded-lg border px-3 py-2 text-sm" disabled={loading} onClick={() => void loadEva()}>读取 Eva</button></div><p className="text-xs text-neutral-500">本页不伪造人工审批队列；Eva 审批仍由 auth-web 控制台负责人处理。</p>{eva && Object.keys(eva).length > 0 && <pre className="max-h-[32rem] overflow-auto whitespace-pre-wrap rounded-lg bg-black/5 p-3 text-xs dark:bg-white/5">{pretty(eva)}</pre>}{message && <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-lg bg-black/5 p-3 text-xs dark:bg-white/5">{message}</pre>}{error && <pre className="whitespace-pre-wrap rounded-lg bg-red-500/10 p-3 text-sm text-red-700 dark:text-red-300">{error}</pre>}</div>
    </section>
  );
}
