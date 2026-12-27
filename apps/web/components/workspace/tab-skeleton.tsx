/** Placeholder blocks while a tab's chunk or data loads; `label` is the screen-reader text. */
export function TabSkeleton({ label }: { label: string }) {
  return (
    <div aria-busy="true" role="status" className="grid max-w-[720px] animate-pulse gap-3">
      <span className="sr-only">{label}</span>
      <div className="h-7 w-48 rounded-md bg-gray-200" />
      <div className="h-4 w-full rounded-md bg-gray-200" />
      <div className="h-4 w-2/3 rounded-md bg-gray-200" />
      <div className="mt-4 h-32 w-full rounded-xl bg-gray-200" />
    </div>
  );
}
