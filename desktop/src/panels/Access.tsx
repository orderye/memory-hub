import { useCallback, useEffect, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  Copy01Icon,
  PlusSignIcon,
  RefreshIcon,
  SecurityLockIcon,
  UserAdd01Icon,
} from "@hugeicons/core-free-icons";
import { Field, FieldLabel } from "@ui-sdk/react/field";
import { isCallError } from "mygo-runtime";
import { GlassButton, GlassSlideToConfirm } from "@/components/liquid-glass";
import { Checkbox } from "@/components/liquid-glass/controls/Checkbox";
import {
  GlassDialog,
  GlassDialogClose,
  GlassDialogContent,
  GlassDialogDescription,
  GlassDialogFooter,
  GlassDialogTitle,
} from "@/components/liquid-glass/glass-dialog";
import { GlassInput } from "@/components/liquid-glass/glass-input";
import { GlassSelect } from "@/components/liquid-glass/glass-select";
import { toast } from "@/components/liquid-glass/glass-toast";
import {
  Hub,
  type Agent,
  type Grant,
  type MCPConfig,
  type Namespace,
  type Registered,
} from "../mygo";

const message = (err: unknown) => (isCallError(err) ? err.message : String(err));

// The kinds the authorization server accepts for an agent.
const kinds = [
  { value: "service", label: "service（机器 Agent）" },
  { value: "assistant", label: "assistant（助手）" },
  { value: "worker", label: "worker（后台任务）" },
];

// The scopes an agent may be given, in the server's own spelling.
const scopes = [
  { value: "memory:read", label: "读（memory:read）" },
  { value: "memory:write", label: "写（memory:write）" },
  { value: "memory:admin", label: "管理（memory:admin）" },
];

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="min-h-0 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
      <h2 className="mb-2 text-sm font-semibold">{title}</h2>
      {children}
    </section>
  );
}

function Empty({ children }: { children: React.ReactNode }) {
  return <p className="text-sm text-neutral-500">{children}</p>;
}

// Copies text to the clipboard, or says so when the app cannot.
async function copy(text: string, label: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(`已复制${label}`);
  } catch {
    toast.error("复制失败：请手动选中后复制");
  }
}

// What the two ways of connecting differ in. The stdio way is not offered
// as a one-click configuration: it needs the database credentials and the
// token secret, and runs as the bootstrap account with every scope.
function BoundaryNote() {
  return (
    <div className="flex flex-col gap-2 text-xs text-neutral-600 dark:text-neutral-300">
      <p>
        <strong>HTTP + Bearer（本向导生成）</strong>：令牌只带这个 Agent 被授予的命名空间与
        scope。撤销授权或停用 Agent 后，重新签发的令牌立即失去对应能力。
      </p>
      <p>
        <strong>stdio 本地代理（不提供一键配置）</strong>：需要把数据库连接串与令牌密钥交给
        外部进程，并以 <code>HUB_STDIO_LOCAL_AGENT</code> 启动——它等于
        <strong>本账户内全权限</strong>，可读写全部命名空间并带 Admin scope。桌面端内部用的就是
        这一种；外部 Agent 请用 HTTP。
      </p>
    </div>
  );
}

export default function Access({
  ready,
  authEndpoint,
}: {
  ready: boolean;
  authEndpoint?: string;
}) {
  const [agents, setAgents] = useState<Agent[]>([]);
  const [namespaces, setNamespaces] = useState<Namespace[]>([]);
  const [grants, setGrants] = useState<Grant[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  // Registering an agent: the secret comes back once and is shown once.
  const [creating, setCreating] = useState(false);
  const [draftID, setDraftID] = useState("");
  const [draftName, setDraftName] = useState("");
  const [draftKind, setDraftKind] = useState("service");
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState("");
  const [registered, setRegistered] = useState<Registered | null>(null);

  // Granting a namespace to an agent.
  const [granting, setGranting] = useState(false);
  const [grantNamespace, setGrantNamespace] = useState<string | null>(null);
  const [grantAgent, setGrantAgent] = useState<string | null>(null);
  const [grantScopes, setGrantScopes] = useState<string[]>(["memory:read"]);
  const [grantingBusy, setGrantingBusy] = useState(false);
  const [grantError, setGrantError] = useState("");

  // The onboarding guide: a ready-to-paste MCP entry for one agent.
  const [guideFor, setGuideFor] = useState<string | null>(null);
  const [guideSecret, setGuideSecret] = useState("");
  const [guideConfig, setGuideConfig] = useState<MCPConfig | null>(null);
  const [guideBusy, setGuideBusy] = useState(false);
  const [guideError, setGuideError] = useState("");

  const load = useCallback(async () => {
    setBusy(true);
    setError("");
    try {
      const [agentList, namespaceList, grantList] = await Promise.all([
        Hub.agents(),
        Hub.authNamespaces(),
        Hub.grants(),
      ]);
      setAgents(agentList);
      setNamespaces(namespaceList);
      setGrants(grantList);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    if (!ready) return;
    void load();
  }, [ready, load]);

  const startCreate = () => {
    setFormError("");
    setDraftID("");
    setDraftName("");
    setDraftKind("service");
    setCreating(true);
  };

  const save = async () => {
    const id = draftID.trim();
    const name = draftName.trim();
    if (id === "" || name === "") {
      setFormError("Agent ID 与名称都不能为空。");
      throw new Error("Agent ID 与名称都不能为空。");
    }
    // The server upserts on agent_id: registering an id that already
    // exists replaces its name and its secret, and the old secret stops
    // working at once. Say so rather than let that happen silently.
    const existing = agents.find((agent) => agent.id === id);
    if (existing) {
      setFormError(
        `「${id}」已注册（${existing.name}）。重新注册会换掉它的 client_secret，旧的立即失效。`,
      );
      throw new Error("Agent ID 已存在");
    }
    setSaving(true);
    setFormError("");
    try {
      const result = await Hub.registerAgent(id, name, draftKind);
      if (!result) {
        setFormError("注册失败：授权服务没有返回结果");
        throw new Error("授权服务没有返回结果");
      }
      setCreating(false);
      setRegistered(result);
      toast.success("已注册");
      await load();
      // The secret is in hand right now, which is the only time it is:
      // hand it to the guide rather than make the user paste it back.
      startGuide(result.agent.id, result.secret);
    } catch (err) {
      setFormError(message(err));
      throw err;
    } finally {
      setSaving(false);
    }
  };

  const startGrant = (agent: string) => {
    setGrantError("");
    setGrantAgent(agent);
    setGrantNamespace(namespaces[0]?.name ?? null);
    setGrantScopes(["memory:read"]);
    setGranting(true);
  };

  const submitGrant = async () => {
    if (!grantNamespace || !grantAgent) {
      setGrantError("要先选一个命名空间。");
      throw new Error("要先选一个命名空间。");
    }
    setGrantingBusy(true);
    setGrantError("");
    try {
      await Hub.grant(
        grantNamespace,
        grantAgent,
        grantScopes.includes("memory:read"),
        grantScopes.includes("memory:write"),
      );
      setGranting(false);
      toast.success("已授权");
      await load();
    } catch (err) {
      setGrantError(message(err));
      throw err;
    } finally {
      setGrantingBusy(false);
    }
  };

  const revoke = async (namespace: string, agent: string) => {
    await Hub.revokeGrant(namespace, agent);
    toast.success("已撤销");
    await load();
  };

  const toggleStatus = async (agent: Agent) => {
    const next = agent.status === "active" ? "suspended" : "active";
    await Hub.setAgentStatus(agent.id, next);
    toast.success(next === "active" ? "已恢复" : "已停用");
    await load();
  };

  // The secret is only ever in memory: it was shown once when the agent
  // was registered, and the guide asks for it again rather than store it.
  const startGuide = (agentID: string, secret = "") => {
    setGuideFor(agentID);
    setGuideSecret(secret);
    setGuideConfig(null);
    setGuideError("");
  };

  const generateGuide = async () => {
    if (!guideFor) return;
    if (guideSecret.trim() === "") {
      setGuideError("需要这个 Agent 的 client_secret 才能签发令牌。");
      throw new Error("缺少 client_secret");
    }
    setGuideBusy(true);
    setGuideError("");
    try {
      setGuideConfig(await Hub.mcpConfigFor(guideFor, guideSecret.trim()));
    } catch (err) {
      setGuideError(message(err));
      throw err;
    } finally {
      setGuideBusy(false);
    }
  };

  if (!ready) {
    return <p className="p-4 text-sm text-neutral-500">授权服务未就绪。</p>;
  }

  return (
    <div className="flex min-h-0 flex-col gap-3">
      <div className="flex items-center gap-2">
        <GlassButton
          size="lg"
          material="tinted"
          className="bg-neutral-900 text-white"
          icon={<HugeiconsIcon icon={UserAdd01Icon} />}
          iconPosition="start"
          onClick={startCreate}
        >
          注册 Agent
        </GlassButton>
        <GlassButton
          size="lg"
          className="w-12 !px-0"
          aria-label="刷新"
          disabled={busy}
          onClick={() => void load()}
        >
          <HugeiconsIcon icon={RefreshIcon} />
        </GlassButton>
        {authEndpoint && (
          <span className="ml-auto truncate font-mono text-xs text-neutral-500">
            {authEndpoint}
          </span>
        )}
      </div>

      {error && <p className="text-sm text-red-600 dark:text-red-400">{error}</p>}

      <Section title="Agent">
        {agents.length === 0 ? (
          <Empty>还没有注册任何 Agent。</Empty>
        ) : (
          <ul className="divide-y divide-black/5 dark:divide-white/5">
            {agents.map((agent) => (
              <li key={agent.id} className="flex items-center gap-3 py-2">
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-mono text-xs">{agent.id}</span>
                  <span className="block truncate text-sm">
                    {agent.name} · {agent.kind} · {agent.confidential ? "机密" : "公共"}
                  </span>
                  <span className="block truncate text-xs text-neutral-500">
                    {agent.status}
                    {agent.maxScopes.length > 0 ? ` · ${agent.maxScopes.join(" ")}` : ""}
                  </span>
                </span>
                <GlassButton
                  size="sm"
                  icon={<HugeiconsIcon icon={SecurityLockIcon} />}
                  iconPosition="start"
                  disabled={namespaces.length === 0}
                  onClick={() => startGrant(agent.id)}
                >
                  授权
                </GlassButton>
                <GlassButton size="sm" onClick={() => startGuide(agent.id)}>
                  接入向导
                </GlassButton>
                <GlassButton size="sm" onClick={() => void toggleStatus(agent)}>
                  {agent.status === "active" ? "停用" : "恢复"}
                </GlassButton>
              </li>
            ))}
          </ul>
        )}
      </Section>

      <Section title="命名空间">
        {namespaces.length === 0 ? (
          <Empty>还没有命名空间：首次写入记忆时自动创建。</Empty>
        ) : (
          <ul className="divide-y divide-black/5 dark:divide-white/5">
            {namespaces.map((ns) => (
              <li key={ns.name} className="flex items-baseline justify-between gap-3 py-2">
                <span className="truncate font-mono text-xs">{ns.name}</span>
                <span className="shrink-0 text-xs text-neutral-500">
                  owner {ns.owner} · {ns.createdAt}
                </span>
              </li>
            ))}
          </ul>
        )}
      </Section>

      <Section title="授权">
        {grants.length === 0 ? (
          <Empty>暂无授权记录。给 Agent 授权后，它才能读到对应命名空间。</Empty>
        ) : (
          <ul className="divide-y divide-black/5 dark:divide-white/5">
            {grants.map((grant) => (
              <li
                key={`${grant.namespace}:${grant.agent}`}
                className="flex items-center gap-3 py-2"
              >
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-mono text-xs">
                    {grant.namespace} → {grant.agent}
                  </span>
                  <span className="block text-xs text-neutral-500">
                    {grant.read && grant.write ? "读写" : grant.read ? "只读" : "只写"}
                    {grant.grantedBy ? ` · 授予人 ${grant.grantedBy}` : ""}
                  </span>
                </span>
                <GlassSlideToConfirm
                  size="sm"
                  fillClassName="bg-[#ff383c] text-white"
                  pendingLabel="正在撤销"
                  successLabel="已撤销"
                  errorLabel="撤销失败"
                  onConfirm={() => revoke(grant.namespace, grant.agent)}
                  onConfirmError={(err) => toast.error(message(err))}
                >
                  滑动撤销
                </GlassSlideToConfirm>
              </li>
            ))}
          </ul>
        )}
      </Section>

      {/* Register an agent. The secret it generates is shown once, after. */}
      <GlassDialog open={creating} onOpenChange={(open) => !open && setCreating(false)}>
        <GlassDialogContent>
          <GlassDialogTitle>注册 Agent</GlassDialogTitle>
          <GlassDialogDescription>
            注册一个机密客户端。授权服务会生成 client_secret，它只显示一次。
          </GlassDialogDescription>
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
            <Field className="flex flex-col gap-1.5">
              <FieldLabel className="text-sm font-medium">Agent ID</FieldLabel>
              <GlassInput
                value={draftID}
                placeholder="my-agent"
                onValueChange={setDraftID}
                clearLabel="清除"
                className="w-full"
              />
            </Field>
            <Field className="flex flex-col gap-1.5">
              <FieldLabel className="text-sm font-medium">名称</FieldLabel>
              <GlassInput
                value={draftName}
                placeholder="我的助手"
                onValueChange={setDraftName}
                clearLabel="清除"
                className="w-full"
              />
            </Field>
            <GlassSelect
              label="类型"
              options={kinds}
              value={draftKind}
              onValueChange={(value) => value && setDraftKind(value)}
              className="w-full"
            />
            {formError && (
              <p className="text-sm text-red-600 dark:text-red-400">{formError}</p>
            )}
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="quiet">取消</GlassDialogClose>
            <GlassDialogClose
              variant="solid"
              action={() => save().catch(() => undefined)}
              disabled={saving}
            >
              {saving ? "注册中…" : "注册"}
            </GlassDialogClose>
          </GlassDialogFooter>
        </GlassDialogContent>
      </GlassDialog>

      {/* The one time the secret is shown. */}
      <GlassDialog open={registered !== null} onOpenChange={(open) => !open && setRegistered(null)}>
        <GlassDialogContent>
          <GlassDialogTitle>已注册：{registered?.agent.id}</GlassDialogTitle>
          <GlassDialogDescription>
            client_secret 只显示这一次。关掉这个窗口后就取不回了，请先复制保存。
          </GlassDialogDescription>
          <div className="min-h-0 overflow-y-auto">
            <pre className="select-all break-all rounded-2xl border border-black/10 bg-white/70 p-3 font-mono text-xs dark:border-white/10 dark:bg-neutral-900/70">
              {registered?.secret}
            </pre>
            <div className="mt-2 flex justify-end">
              <GlassButton
                size="sm"
                icon={<HugeiconsIcon icon={Copy01Icon} />}
                iconPosition="start"
                onClick={() => void copy(registered?.secret ?? "", " client_secret")}
              >
                复制
              </GlassButton>
            </div>
            <p className="mt-3 text-xs text-neutral-500">
              接下来给它授权一个命名空间，然后生成接入配置即可。
            </p>
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="solid">我已保存</GlassDialogClose>
          </GlassDialogFooter>
        </GlassDialogContent>
      </GlassDialog>

      {/* Onboarding: a ready-to-paste MCP entry for one agent. */}
      <GlassDialog open={guideFor !== null} onOpenChange={(open) => !open && setGuideFor(null)}>
        <GlassDialogContent>
          <GlassDialogTitle>接入向导：{guideFor}</GlassDialogTitle>
          <GlassDialogDescription>
            生成一份可直接粘贴的 MCP 配置，内含为这个 Agent 现签的令牌。
          </GlassDialogDescription>
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
            {!guideConfig && (
              <Field className="flex flex-col gap-1.5">
                <FieldLabel className="text-sm font-medium">client_secret</FieldLabel>
                <GlassInput
                  value={guideSecret}
                  placeholder="注册时显示的那一串"
                  onValueChange={setGuideSecret}
                  clearLabel="清除"
                  className="w-full"
                />
                <span className="text-xs text-neutral-500">
                  授权服务只保存它的哈希，签发令牌时需要原值。它不会被存进配置文件以外的地方。
                </span>
              </Field>
            )}

            {guideConfig && (
              <>
                <pre className="select-all whitespace-pre-wrap break-all rounded-2xl border border-black/10 bg-white/70 p-3 font-mono text-xs dark:border-white/10 dark:bg-neutral-900/70">
                  {guideConfig.json}
                </pre>
                <div className="flex items-center gap-2">
                  <GlassButton
                    size="sm"
                    icon={<HugeiconsIcon icon={Copy01Icon} />}
                    iconPosition="start"
                    onClick={() => void copy(guideConfig.json, "配置")}
                  >
                    复制配置
                  </GlassButton>
                  <span className="text-xs text-neutral-500">
                    令牌约 {Math.round(guideConfig.expiresIn / 60)} 分钟后过期，过期后回来重新生成。
                  </span>
                </div>
                <div className="text-xs text-neutral-600 dark:text-neutral-300">
                  <p className="font-medium">这个令牌能访问：</p>
                  {guideConfig.grants.length === 0 ? (
                    <p className="mt-1 text-amber-600 dark:text-amber-400">
                      还没有任何授权——先在「授权」里给它一个命名空间，否则它读不到记忆。
                    </p>
                  ) : (
                    <ul className="mt-1 list-inside list-disc">
                      {guideConfig.grants.map((grant) => (
                        <li key={grant.namespace}>
                          <code>{grant.namespace}</code>
                          {grant.read && grant.write ? " 读写" : grant.read ? " 只读" : " 只写"}
                        </li>
                      ))}
                    </ul>
                  )}
                  <p className="mt-1">scope：{guideConfig.scopes.join(" ") || "—"}</p>
                </div>
              </>
            )}

            <BoundaryNote />

            {guideError && (
              <p className="text-sm text-red-600 dark:text-red-400">{guideError}</p>
            )}
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="quiet">关闭</GlassDialogClose>
            {!guideConfig && (
              <GlassDialogClose
                variant="solid"
                action={() => generateGuide().catch(() => undefined)}
                disabled={guideBusy}
              >
                {guideBusy ? "签发中…" : "生成配置"}
              </GlassDialogClose>
            )}
          </GlassDialogFooter>
        </GlassDialogContent>
      </GlassDialog>

      {/* Grant a namespace to an agent. */}
      <GlassDialog open={granting} onOpenChange={(open) => !open && setGranting(false)}>
        <GlassDialogContent>
          <GlassDialogTitle>授权：{grantAgent}</GlassDialogTitle>
          <GlassDialogDescription>
            授权后需重新签发令牌才生效——grants 在签发令牌时解析进令牌。
          </GlassDialogDescription>
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
            <GlassSelect
              label="命名空间"
              placeholder="选择命名空间"
              options={namespaces.map((ns) => ({ value: ns.name, label: ns.name }))}
              value={grantNamespace}
              onValueChange={setGrantNamespace}
              className="w-full"
            />
            <Field className="flex flex-col gap-1.5">
              <FieldLabel className="text-sm font-medium">权限</FieldLabel>
              <div className="flex flex-col gap-2">
                {scopes.map((scope) => (
                  <Checkbox
                    key={scope.value}
                    size="sm"
                    label={scope.label}
                    checked={grantScopes.includes(scope.value)}
                    onChange={(checked) =>
                      setGrantScopes((current) =>
                        checked
                          ? [...current, scope.value]
                          : current.filter((value) => value !== scope.value),
                      )
                    }
                  />
                ))}
              </div>
            </Field>
            {grantError && (
              <p className="text-sm text-red-600 dark:text-red-400">{grantError}</p>
            )}
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="quiet">取消</GlassDialogClose>
            <GlassDialogClose
              variant="solid"
              action={() => submitGrant().catch(() => undefined)}
              disabled={grantingBusy}
            >
              {grantingBusy ? "授权中…" : "授权"}
            </GlassDialogClose>
          </GlassDialogFooter>
        </GlassDialogContent>
      </GlassDialog>
    </div>
  );
}
