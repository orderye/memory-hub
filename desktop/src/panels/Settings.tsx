import { useEffect, useState } from "react";
import { Field, FieldLabel } from "@ui-sdk/react/field";
import { isCallError } from "mygo-runtime";
import { GlassActionButton } from "@/components/liquid-glass";
import { GlassInput } from "@/components/liquid-glass/glass-input";
import { GlassSelect } from "@/components/liquid-glass/glass-select";
import { Switch } from "@/components/liquid-glass/controls/Switch";
import { toast } from "@/components/liquid-glass/glass-toast";
import { Hub, type Config } from "../mygo";

const profiles = [
  { value: "lite", label: "个人轻量（lite）" },
  { value: "production", label: "完整（production）" },
];

function message(err: unknown) {
  return isCallError(err) ? err.message : String(err);
}

export default function Settings() {
  const [cfg, setCfg] = useState<Config | null>(null);
  const [port, setPort] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [hasKey, setHasKey] = useState(false);
  const [store, setStore] = useState("");
  const [updateVersion, setUpdateVersion] = useState("");
  const [updateChecking, setUpdateChecking] = useState(false);

  useEffect(() => {
    void Hub.config().then((loaded) => {
      setCfg(loaded);
      setPort(String(loaded.pgPort));
    });
    void Hub.hasEmbedAPIKey().then(setHasKey);
    void Hub.secretStore().then(setStore);
  }, []);

  if (!cfg) {
    return <p className="p-4 text-sm text-neutral-500">读取配置中…</p>;
  }

  const semantic = cfg.embedProvider !== "off";
  const update = (patch: Partial<Config>) => setCfg({ ...cfg, ...patch });

  const save = async () => {
    const pgPort = Number(port);
    if (!Number.isInteger(pgPort)) {
      throw new Error("PostgreSQL 端口必须是整数");
    }
    await Hub.saveConfig({ ...cfg, pgPort });
    if (apiKey.trim() !== "") {
      await Hub.setEmbedAPIKey(apiKey.trim());
      setApiKey("");
      setHasKey(true);
    }
    await Hub.restart();
  };

  const checkUpdate = async () => {
    setUpdateChecking(true);
    try {
      const update = await Hub.checkForUpdate();
      if (!update) {
        throw new Error("更新检查未返回结果");
      }
      setUpdateVersion(update.version ?? "");
      if (!update.version) toast.success(update.enabled ? "当前已是最新版本" : "当前构建未启用自动更新");
    } catch (err) {
      toast.error(message(err));
    } finally {
      setUpdateChecking(false);
    }
  };

  return (
    <section className="flex min-h-0 flex-col gap-3 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
      <h2 className="text-sm font-semibold">设置</h2>

      <GlassSelect
        label="部署档位"
        options={profiles}
        value={cfg.profile}
        onValueChange={(value) => value && update({ profile: value })}
        className="w-full"
      />

      <Field className="flex flex-col gap-1.5">
        <FieldLabel className="text-sm font-medium">MCP 监听地址</FieldLabel>
        <GlassInput
          size="lg"
          value={cfg.mcpBind}
          onValueChange={(value) => update({ mcpBind: value })}
          clearLabel="清除"
          className="w-full"
        />
      </Field>

      <Field className="flex flex-col gap-1.5">
        <FieldLabel className="text-sm font-medium">授权服务监听地址</FieldLabel>
        <GlassInput
          size="lg"
          value={cfg.authBind}
          onValueChange={(value) => update({ authBind: value })}
          clearLabel="清除"
          className="w-full"
        />
        <span className="text-xs text-neutral-500 dark:text-neutral-400">
          外部 Agent 取令牌与登录控制台的地址。默认只绑回环（127.0.0.1），不暴露到网络；
          改成对外地址前请确认这台机器在可信网络里。
        </span>
      </Field>

      <Field className="flex flex-col gap-1.5">
        <FieldLabel className="text-sm font-medium">PostgreSQL 端口</FieldLabel>
        <GlassInput
          size="lg"
          inputMode="numeric"
          value={port}
          onValueChange={setPort}
          clearLabel="清除"
          className="w-full"
        />
      </Field>

      <p className="text-xs text-neutral-500 dark:text-neutral-400">
        数据库 {cfg.dbName} · 角色 {cfg.dbUser} · 向量维度 {cfg.embedDim}
      </p>
      <p className="text-xs text-neutral-500 dark:text-neutral-400">
        密钥存储：{store === "keychain" ? "系统钥匙串" : "本地文件（仅当前用户可读）"}
      </p>

      <div className="flex items-center justify-between gap-3 rounded-xl border border-black/10 p-3 dark:border-white/10">
        <div>
          <p className="text-sm font-medium">应用更新</p>
          <p className="text-xs text-neutral-500 dark:text-neutral-400">
            {updateVersion ? `发现新版本 ${updateVersion}` : "通过签名的 GitHub 更新档案检查补丁版本"}
          </p>
        </div>
        {updateVersion ? (
          <GlassActionButton
            material="tinted"
            size="sm"
            pendingLabel="正在安装"
            successLabel="即将重启"
            errorLabel="失败"
            onAction={() => Hub.installUpdate()}
            onActionError={(err) => toast.error(message(err))}
          >
            安装并重启
          </GlassActionButton>
        ) : (
          <GlassActionButton
            material="tinted"
            size="sm"
            pendingLabel="检查中"
            successLabel="已检查"
            errorLabel="失败"
            onAction={checkUpdate}
            disabled={updateChecking}
            onActionError={(err) => toast.error(message(err))}
          >
            检查更新
          </GlassActionButton>
        )}
      </div>

      <Switch
        label="启用语义检索"
        description="需要本机或远程的嵌入服务；关闭时只做关键词检索"
        checked={semantic}
        onChange={(on) => update({ embedProvider: on ? "http" : "off" })}
      />

      {semantic && (
        <>
          <Field className="flex flex-col gap-1.5">
            <FieldLabel className="text-sm font-medium">嵌入端点</FieldLabel>
            <GlassInput
              size="lg"
              value={cfg.embedEndpoint}
              placeholder="http://127.0.0.1:11434/v1/embeddings"
              onValueChange={(value) => update({ embedEndpoint: value })}
              clearLabel="清除"
              className="w-full"
            />
          </Field>

          <Field className="flex flex-col gap-1.5">
            <FieldLabel className="text-sm font-medium">嵌入模型</FieldLabel>
            <GlassInput
              size="lg"
              value={cfg.embedModel}
              onValueChange={(value) => update({ embedModel: value })}
              clearLabel="清除"
              className="w-full"
            />
          </Field>

          <Field className="flex flex-col gap-1.5">
            <FieldLabel className="text-sm font-medium">
              嵌入 API Key{hasKey ? "（已保存，留空则不变）" : ""}
            </FieldLabel>
            <GlassInput
              size="lg"
              type="password"
              value={apiKey}
              onValueChange={setApiKey}
              clearLabel="清除"
              className="w-full"
            />
          </Field>
        </>
      )}

      <Switch
        label="随应用启动自动拉起"
        description="打开应用时启动数据库与 MCP 服务"
        checked={cfg.autoStart}
        onChange={(on) => update({ autoStart: on })}
      />

      <div className="flex justify-end pt-1">
        <GlassActionButton
          material="tinted"
          className="bg-neutral-900 text-white"
          size="lg"
          pendingLabel="正在重启"
          successLabel="已重启"
          errorLabel="失败"
          onAction={save}
          onActionError={(err) => toast.error(message(err))}
        >
          保存并重启
        </GlassActionButton>
      </div>
    </section>
  );
}
