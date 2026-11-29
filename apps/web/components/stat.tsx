/** A labelled value (mono, tabular figures); `testId` is what e2e tests read. */
export function Stat({ label, value, testId }: { label: string; value: string; testId: string }) {
  return (
    <div>
      <div className="text-[13px] text-gray-900">{label}</div>
      <div data-testid={testId} className="mt-1 font-mono text-sm tabular-nums">
        {value}
      </div>
    </div>
  );
}
