import { useCallback, useEffect, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  ArchiveIcon,
  Edit02Icon,
  PlusSignIcon,
  RefreshIcon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { Field, FieldLabel } from "@ui-sdk/react/field";
import { isCallError } from "mygo-runtime";
import { GlassButton, GlassSlideToConfirm } from "@/components/liquid-glass";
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
import { Hub, type Memory, type SearchHit } from "../mygo";

const message = (err: unknown) => (isCallError(err) ? err.message : String(err));

// The kinds the server's memory_put accepts, in the order its schema lists them.
const kinds = [
  { value: "fact", label: "事实" },
  { value: "preference", label: "偏好" },
  { value: "episode", label: "事件" },
  { value: "note", label: "笔记" },
  { value: "skill", label: "技能" },
  { value: "procedure", label: "流程" },
];

// The panel keeps one entry per line rather than a tag editor: the server
// stores them as a list of strings, and this is what reads back.
const parseTags = (text: string) =>
  text
    .split("\n")
    .map((tag) => tag.trim())
    .filter((tag) => tag !== "");

type Draft = {
  namespace: string;
  key: string;
  kind: string;
  content: string;
  tags: string;
};

const emptyDraft = (namespace: string): Draft => ({
  namespace,
  key: "",
  kind: "fact",
  content: "",
  tags: "",
});

const draftOf = (memory: Memory): Draft => ({
  namespace: memory.namespace,
  key: memory.key ?? "",
  kind: memory.kind,
  content: memory.content,
  tags: memory.tags.join("\n"),
});

export default function MemoryPanel({
  ready,
  writable,
  writeError,
}: {
  ready: boolean;
  writable: boolean;
  writeError?: string;
}) {
  const [namespaces, setNamespaces] = useState<string[]>([]);
  const [namespace, setNamespace] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [items, setItems] = useState<Memory[]>([]);
  const [searched, setSearched] = useState(false);
  const [note, setNote] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<Memory | null>(null);
  // creating opens the form for a new entry; editing holds the entry being revised.
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Memory | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState("");

  const load = useCallback(async (ns: string, text: string) => {
    setBusy(true);
    setError("");
    try {
      if (text.trim() === "") {
        const page = await Hub.list(ns, 50, "");
        setItems(page.items);
        setHits([]);
        setSearched(false);
        setNote(page.items.length === 0 ? "这个命名空间还没有记忆。" : "");
      } else {
        const result = await Hub.search(text, ns, 20);
        setHits(result.results);
        setItems([]);
        setSearched(true);
        setNote(
          result.no_reliable_match
            ? result.reason
            : result.keyword_only
              ? "语义检索未启用，当前只按关键词匹配。"
              : "",
        );
      }
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }, []);

  const loadNamespaces = useCallback(async () => {
    setError("");
    try {
      const list = await Hub.namespaces();
      setNamespaces(list);
      setNamespace((current) => {
        if (current && list.includes(current)) return current;
        return list.includes("default") ? "default" : (list[0] ?? null);
      });
    } catch (err) {
      setError(message(err));
    }
  }, []);

  useEffect(() => {
    if (!ready) return;
    void loadNamespaces();
  }, [ready, loadNamespaces]);

  useEffect(() => {
    if (!ready || !namespace) return;
    void load(namespace, query);
  }, [ready, namespace, load]);

  const open = async (memory: Memory) => {
    setSelected(memory);
    try {
      setSelected(await Hub.get(memory.namespace, memory.id));
    } catch {
      // The row already holds the entry: keep it rather than show an error.
    }
  };

  const startCreate = () => {
    if (!namespace) return;
    setFormError("");
    setEditing(null);
    setDraft(emptyDraft(namespace));
    setCreating(true);
  };

  const startEdit = (memory: Memory) => {
    setFormError("");
    setCreating(false);
    setEditing(memory);
    setDraft(draftOf(memory));
  };

  const closeForm = () => {
    setCreating(false);
    setEditing(null);
    setDraft(null);
    setFormError("");
  };

  const save = async () => {
    if (!draft) return;
    const content = draft.content.trim();
    if (content === "") {
      setFormError("正文不能为空。");
      // Rejecting keeps the dialog open and the form on screen, which is
      // what an empty body needs: the user has something to fix.
      throw new Error("正文不能为空。");
    }
    setSaving(true);
    setFormError("");
    try {
      const tags = parseTags(draft.tags);
      const saved = editing
        ? await Hub.update(draft.namespace, editing.id, draft.kind, content, tags)
        : await Hub.put(draft.namespace, draft.key.trim(), draft.kind, content, tags);
      closeForm();
      setSelected(saved);
      toast.success(editing ? "已修订" : "已写入");
      if (namespace) await load(namespace, query);
    } catch (err) {
      setFormError(message(err));
      // The dialog stays open on a rejection, with the reason in the form.
      throw err;
    } finally {
      setSaving(false);
    }
  };

  const archive = async (memory: Memory) => {
    await Hub.archive(memory.namespace, memory.id);
    setSelected(null);
    toast.success("已归档");
    if (namespace) await load(namespace, query);
  };

  if (!ready) {
    return <p className="p-4 text-sm text-neutral-500">本地会话未就绪，无法浏览记忆。</p>;
  }

  const rows = searched ? hits.map((hit) => hit.memory) : items;
  const scoreOf = (memory: Memory) =>
    hits.find((hit) => hit.memory.id === memory.id)?.score;

  return (
    <div className="flex min-h-0 flex-col gap-3">
      <div className="flex items-center gap-2">
        <GlassSelect
          label="命名空间"
          placeholder="选择命名空间"
          options={namespaces.map((name) => ({ value: name, label: name }))}
          value={namespace}
          onValueChange={setNamespace}
          className="w-56"
        />
        <Field className="min-w-0 flex-1">
          <FieldLabel className="sr-only">检索</FieldLabel>
          <GlassInput
            size="lg"
            value={query}
            placeholder="检索这个命名空间里的记忆"
            onValueChange={setQuery}
            onKeyDown={(event) => {
              if (event.key === "Enter" && namespace) void load(namespace, query);
            }}
            clearLabel="清除"
            className="w-full"
          />
        </Field>
        <GlassButton
          size="lg"
          material="tinted"
          className="bg-neutral-900 text-white"
          icon={<HugeiconsIcon icon={Search01Icon} />}
          iconPosition="start"
          disabled={busy || !namespace}
          onClick={() => namespace && load(namespace, query)}
        >
          检索
        </GlassButton>
        <GlassButton
          size="lg"
          material="tinted"
          className="bg-neutral-900 text-white"
          icon={<HugeiconsIcon icon={PlusSignIcon} />}
          iconPosition="start"
          disabled={!writable || !namespace}
          onClick={startCreate}
        >
          新建
        </GlassButton>
        <GlassButton
          size="lg"
          className="w-12 !px-0"
          aria-label="刷新"
          disabled={busy}
          onClick={() => void loadNamespaces()}
        >
          <HugeiconsIcon icon={RefreshIcon} />
        </GlassButton>
      </div>

      {error && <p className="text-sm text-red-600 dark:text-red-400">{error}</p>}
      {note && <p className="text-sm text-neutral-600 dark:text-neutral-300">{note}</p>}
      {!writable && writeError && (
        <p className="rounded-2xl border border-amber-500/30 bg-amber-500/10 p-3 text-sm">
          写入不可用：{writeError}
        </p>
      )}

      <section className="min-h-0 flex-1 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
        {rows.length === 0 ? (
          <p className="text-sm text-neutral-500">
            {namespaces.length === 0
              ? "还没有任何命名空间。用外部 Agent 写入记忆后，这里会出现。"
              : "没有可显示的记忆。"}
          </p>
        ) : (
          <ul className="divide-y divide-black/5 dark:divide-white/5">
            {rows.map((memory) => {
              const score = scoreOf(memory);
              return (
                <li key={memory.id}>
                  <button
                    type="button"
                    className="w-full py-2 text-left outline-none hover:bg-black/5 focus-visible:ring-2 focus-visible:ring-[#3291FF] dark:hover:bg-white/5"
                    onClick={() => void open(memory)}
                  >
                    <span className="flex items-baseline justify-between gap-3">
                      <span className="truncate font-mono text-xs">
                        {memory.key ?? memory.id}
                      </span>
                      <span className="shrink-0 text-xs text-neutral-500">
                        {memory.kind}
                        {score === undefined ? "" : ` · ${score.toFixed(2)}`}
                      </span>
                    </span>
                    <span className="mt-0.5 line-clamp-2 block text-sm text-neutral-700 dark:text-neutral-200">
                      {memory.content}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {/* One entry: what it holds, and what may be done to it. */}
      <GlassDialog
        open={selected !== null}
        onOpenChange={(open) => !open && setSelected(null)}
      >
        <GlassDialogContent>
          <GlassDialogTitle>{selected?.key ?? selected?.id ?? "记忆"}</GlassDialogTitle>
          <GlassDialogDescription>
            {selected ? `${selected.kind} · ${selected.status} · 版本 ${selected.version}` : ""}
          </GlassDialogDescription>
          <div className="min-h-0 overflow-y-auto">
            <p className="whitespace-pre-wrap text-sm">{selected?.content}</p>
            {selected && selected.tags.length > 0 && (
              <p className="mt-3 text-xs text-neutral-500">标签：{selected.tags.join("、")}</p>
            )}
            {selected && (
              <p className="mt-1 text-xs text-neutral-500">
                写入者：{selected.source_agent} · 置信度 {selected.confidence.toFixed(2)}
                {selected.updated_at ? ` · ${selected.updated_at}` : ""}
              </p>
            )}
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="quiet">关闭</GlassDialogClose>
            <GlassButton
              size="lg"
              icon={<HugeiconsIcon icon={Edit02Icon} />}
              iconPosition="start"
              disabled={!writable || !selected}
              onClick={() => selected && startEdit(selected)}
            >
              修订
            </GlassButton>
          </GlassDialogFooter>
          {selected && selected.status === "active" && writable && (
            <GlassSlideToConfirm
              size="md"
              fillClassName="bg-[#ff383c] text-white"
              pendingLabel="正在归档"
              successLabel="已归档"
              errorLabel="归档失败"
              onConfirm={() => archive(selected)}
              onConfirmError={(err) => toast.error(message(err))}
            >
              滑动归档这条记忆
            </GlassSlideToConfirm>
          )}
        </GlassDialogContent>
      </GlassDialog>

      {/* One form for both: a new entry, or a revision of the one being edited. */}
      <GlassDialog
        open={creating || editing !== null}
        onOpenChange={(open) => !open && closeForm()}
      >
        <GlassDialogContent>
          <GlassDialogTitle>{editing ? "修订记忆" : "新建记忆"}</GlassDialogTitle>
          <GlassDialogDescription>
            {editing
              ? `修订后版本升到 ${editing.version + 1}，旧版本留在服务端的版本历史里。`
              : `写入 ${draft?.namespace ?? ""}。带业务键时，同键的已有记忆会被修订而不是新建。`}
          </GlassDialogDescription>
          <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
            <GlassSelect
              label="分类"
              options={kinds}
              value={draft?.kind ?? null}
              onValueChange={(value) =>
                value && setDraft((current) => (current ? { ...current, kind: value } : current))
              }
              className="w-full"
            />
            {!editing && (
              <Field className="flex flex-col gap-1.5">
                <FieldLabel className="text-sm font-medium">业务键（可选）</FieldLabel>
                <GlassInput
                  value={draft?.key ?? ""}
                  placeholder="留空则每次新建一条"
                  onValueChange={(value) =>
                    setDraft((current) => (current ? { ...current, key: value } : current))
                  }
                  clearLabel="清除"
                  className="w-full"
                />
              </Field>
            )}
            <Field className="flex flex-col gap-1.5">
              <FieldLabel className="text-sm font-medium">正文</FieldLabel>
              <textarea
                value={draft?.content ?? ""}
                rows={6}
                maxLength={8192}
                placeholder="记忆正文"
                onChange={(event) =>
                  setDraft((current) =>
                    current ? { ...current, content: event.target.value } : current,
                  )
                }
                className="w-full resize-y rounded-2xl border border-black/10 bg-white/70 p-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-[#3291FF] dark:border-white/10 dark:bg-neutral-900/70"
              />
            </Field>
            <Field className="flex flex-col gap-1.5">
              <FieldLabel className="text-sm font-medium">标签（每行一个，可选）</FieldLabel>
              <textarea
                value={draft?.tags ?? ""}
                rows={2}
                placeholder="每行一个标签"
                onChange={(event) =>
                  setDraft((current) =>
                    current ? { ...current, tags: event.target.value } : current,
                  )
                }
                className="w-full resize-y rounded-2xl border border-black/10 bg-white/70 p-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-[#3291FF] dark:border-white/10 dark:bg-neutral-900/70"
              />
            </Field>
            {formError && (
              <p className="text-sm text-red-600 dark:text-red-400">{formError}</p>
            )}
          </div>
          <GlassDialogFooter>
            <GlassDialogClose variant="quiet">取消</GlassDialogClose>
            {/* The action's rejection is already reported in the form, so
                it is caught here: the dialog keeps itself open on a failure. */}
            <GlassDialogClose
              variant="solid"
              action={() => save().catch(() => undefined)}
              disabled={saving}
            >
              {saving ? "保存中…" : "保存"}
            </GlassDialogClose>
          </GlassDialogFooter>
        </GlassDialogContent>
      </GlassDialog>
    </div>
  );
}
