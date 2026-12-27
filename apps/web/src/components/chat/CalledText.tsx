import { Fragment, useMemo } from "react";
import { type FoundCall, type Named, callsIn } from "~/lib/agentCalls";
import { useStore } from "~/state/store";

/** A text as the user wrote it, in which the agents that it calls stand out. */
export function CalledText({ text }: { text: string }) {
  const agents = useStore((s) => s.agents);
  const calls = useMemo(() => {
    const names = agents.flatMap(({ id, name }): Named[] => [{ agentId: id, name }, { agentId: id, name: id }]);
    return callsIn(text, names);
  }, [text, agents]);
  return <Pieces text={text} calls={calls} className="font-medium text-primary" />;
}

export function Pieces({ text, calls, className }: { text: string; calls: FoundCall[]; className: string }) {
  if (calls.length === 0) return text;
  return (
    <>
      {calls.map(({ start, end }, index) => (
        <Fragment key={start}>
          {text.slice(calls[index - 1]?.end ?? 0, start)}
          <span data-call className={className}>{text.slice(start, end)}</span>
        </Fragment>
      ))}
      {text.slice(calls.at(-1)!.end)}
    </>
  );
}
