import type { Status } from "../mygo";

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-4 py-1.5 text-sm">
      <span className="shrink-0 text-neutral-500 dark:text-neutral-400">{label}</span>
      <span className="min-w-0 truncate font-mono text-xs">{value}</span>
    </div>
  );
}

function Panel({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="min-h-0 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
      <h2 className="mb-2 text-sm font-semibold">{title}</h2>
      {children}
    </section>
  );
}

const yesNo = (value: boolean) => (value ? "是" : "否");

export default function Overview({ status }: { status: Status | null }) {
  if (!status) {
    return <p className="p-4 text-sm text-neutral-500">读取状态中…</p>;
  }
  const { pg, mcp } = status;

  return (
    <div className="grid gap-3 lg:grid-cols-2">
      {status.message && (
        <p className="rounded-2xl border border-red-500/30 bg-red-500/10 p-4 text-sm lg:col-span-2">
          {status.message}
        </p>
      )}

      <Panel title="PostgreSQL">
        <Row label="已安装" value={yesNo(pg.installed)} />
        <Row label="版本" value={pg.version || "—"} />
        <Row label="数据目录" value={pg.dataDir} />
        <Row label="端口" value={String(pg.port)} />
        <Row label="已初始化" value={yesNo(pg.initialized)} />
        <Row label="运行中" value={yesNo(pg.running)} />
        <Row label="pgvector" value={yesNo(pg.vectorAvailable)} />
        <Row label="库与扩展就绪" value={yesNo(pg.databaseReady)} />
        {pg.error && <Row label="错误" value={pg.error} />}
      </Panel>

      <Panel title="MCP 服务">
        <Row label="状态" value={mcp.state} />
        <Row label="进程号" value={mcp.pid ? String(mcp.pid) : "—"} />
        <Row label="端点" value={status.endpoint} />
        <Row label="健康" value={yesNo(mcp.healthy)} />
        <Row label="自动重启次数" value={String(mcp.restarts)} />
        <Row label="工具数" value={String(status.tools)} />
        <Row label="本地会话" value={status.local.ready ? "就绪" : (status.local.error ?? "未启动")} />
        {mcp.error && <Row label="错误" value={mcp.error} />}
      </Panel>
    </div>
  );
}
