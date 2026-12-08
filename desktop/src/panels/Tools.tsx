import { useEffect, useState } from "react";
import { isCallError } from "mygo-runtime";
import { Hub, type Tool } from "../mygo";

export default function Tools({ ready }: { ready: boolean }) {
  const [tools, setTools] = useState<Tool[]>([]);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!ready) {
      setTools([]);
      return;
    }
    let alive = true;
    Hub.tools()
      .then((list) => alive && setTools(list))
      .catch((err) => alive && setError(isCallError(err) ? err.message : String(err)));
    return () => {
      alive = false;
    };
  }, [ready]);

  if (!ready) {
    return <p className="p-4 text-sm text-neutral-500">MCP 服务未就绪。</p>;
  }
  if (error) {
    return <p className="p-4 text-sm text-red-600 dark:text-red-400">{error}</p>;
  }

  return (
    <section className="min-h-0 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60">
      <h2 className="mb-2 text-sm font-semibold">{tools.length} 个工具</h2>
      <ul className="divide-y divide-black/5 dark:divide-white/5">
        {tools.map((tool) => (
          <li key={tool.name} className="py-2">
            <p className="font-mono text-xs">{tool.name}</p>
            <p className="mt-0.5 line-clamp-2 text-sm text-neutral-600 dark:text-neutral-300">
              {tool.description}
            </p>
          </li>
        ))}
      </ul>
    </section>
  );
}
