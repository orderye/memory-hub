import { useEffect, useRef, useState } from "react";
import { Channel, isCallError } from "mygo-runtime";
import { Hub } from "../mygo";

const MAX_LINES = 1000;

export default function Logs({ running }: { running: boolean }) {
  const [lines, setLines] = useState<string[]>([]);
  const [error, setError] = useState("");
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!running) {
      setLines([]);
      return;
    }
    let alive = true;
    setError("");
    const channel = new Channel<string>();
    const done = Hub.logs(channel).catch((err) => {
      if (alive) setError(isCallError(err) ? err.message : String(err));
    });
    void (async () => {
      for await (const line of channel) {
        if (!alive) return;
        setLines((previous) => [...previous.slice(-(MAX_LINES - 1)), line]);
      }
    })();
    return () => {
      alive = false;
      channel.close();
      void done;
    };
  }, [running]);

  useEffect(() => {
    box.current?.scrollTo({ top: box.current.scrollHeight });
  }, [lines]);

  if (!running) {
    return <p className="p-4 text-sm text-neutral-500">MCP 服务未运行。</p>;
  }

  return (
    <section className="grid h-full min-h-0 grid-rows-[auto_minmax(0,1fr)] rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
      <h2 className="mb-2 text-sm font-semibold">sidecar 日志</h2>
      {error ? (
        <p className="text-sm text-red-600 dark:text-red-400">{error}</p>
      ) : (
        <div
          ref={box}
          className="min-h-0 overflow-auto font-mono text-xs leading-relaxed whitespace-pre-wrap"
        >
          {lines.map((line, index) => (
            <p key={index}>{line}</p>
          ))}
        </div>
      )}
    </section>
  );
}
