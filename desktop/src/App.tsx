import { useEffect, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { PlayIcon, RefreshIcon, StopIcon } from "@hugeicons/core-free-icons";
import { isCallError } from "mygo-runtime";
import {
  GlassButtonGroup,
  GlassButtonGroupItem,
  GlassTabs,
} from "@/components/liquid-glass";
import { GlassToaster, toast } from "@/components/liquid-glass/glass-toast";
import { Hub, events, type Status } from "./mygo";
import Overview from "./panels/Overview";
import MemoryPanel from "./panels/Memory";
import Access from "./panels/Access";
import Tools from "./panels/Tools";
import Logs from "./panels/Logs";
import Settings from "./panels/Settings";
import BackupRestore from "./panels/BackupRestore";
import ConsolidationEva from "./panels/ConsolidationEva";

const tabs = [
  { value: "overview", label: "概览" },
  { value: "memory", label: "记忆" },
  { value: "access", label: "令牌与授权" },
  { value: "tools", label: "工具" },
  { value: "backup", label: "备份与恢复" },
  { value: "consolidation", label: "整合 / Eva" },
  { value: "logs", label: "日志" },
  { value: "settings", label: "设置" },
] as const;

type Tab = (typeof tabs)[number]["value"];

export default function App() {
  const [tab, setTab] = useState<Tab>("overview");
  const [status, setStatus] = useState<Status | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void Hub.status().then(setStatus);
    return events.status.on(setStatus);
  }, []);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } catch (err) {
      toast.error(isCallError(err) ? err.message : String(err));
    } finally {
      setBusy(false);
      setStatus(await Hub.status());
    }
  };

  const running = status?.mcp.state === "running";

  return (
    <div className="grid h-dvh grid-rows-[auto_minmax(0,1fr)] bg-gradient-to-br from-sky-100 via-indigo-50 to-fuchsia-100 text-neutral-900 dark:from-slate-900 dark:via-indigo-950 dark:to-fuchsia-950 dark:text-white">
      <header className="titlebar flex h-14 items-center gap-2">
        <span className="text-sm font-semibold">记忆中枢</span>
        <GlassTabs
          aria-label="分区"
          className="mx-auto"
          value={tab}
          onValueChange={setTab}
          options={tabs}
        />
        <GlassButtonGroup aria-label="服务控制">
          <GlassButtonGroupItem
            reveal="启动"
            disabled={busy || running}
            onClick={() => run(Hub.start)}
          >
            <HugeiconsIcon icon={PlayIcon} />
          </GlassButtonGroupItem>
          <GlassButtonGroupItem
            reveal="停止"
            disabled={busy || !status?.mcp.pid}
            onClick={() => run(Hub.stop)}
          >
            <HugeiconsIcon icon={StopIcon} />
          </GlassButtonGroupItem>
          <GlassButtonGroupItem
            reveal="重启"
            disabled={busy}
            onClick={() => run(Hub.restart)}
          >
            <HugeiconsIcon icon={RefreshIcon} />
          </GlassButtonGroupItem>
        </GlassButtonGroup>
      </header>

      <main className="min-h-0 overflow-auto p-3">
        {tab === "overview" && <Overview status={status} />}
        {tab === "memory" && (
          <MemoryPanel
            ready={status?.local.ready ?? false}
            writable={status?.local.bootstrapped ?? false}
            writeError={status?.local.bootstrapError}
          />
        )}
        {tab === "access" && (
          <Access
            ready={status?.auth.state === "running"}
            authEndpoint={status?.authEndpoint}
          />
        )}
        {tab === "tools" && <Tools ready={status?.ready ?? false} />}
        {tab === "backup" && <BackupRestore ready={status?.local.ready ?? false} />}
        {tab === "consolidation" && <ConsolidationEva ready={status?.local.ready ?? false} />}
        {tab === "logs" && <Logs running={status?.mcp.pid !== undefined && status.mcp.pid > 0} />}
        {tab === "settings" && <Settings />}
      </main>

      <GlassToaster />
    </div>
  );
}
