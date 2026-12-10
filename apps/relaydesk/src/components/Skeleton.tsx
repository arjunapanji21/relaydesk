// Skeleton loading placeholders (DESIGN.md §5.1).
export function SkeletonRow({ width = "100%" }: { width?: string }) {
  return <div className="skeleton h-3.5" style={{ width }} aria-hidden />;
}

export function SkeletonBlock({ height = 64 }: { height?: number }) {
  return <div className="skeleton w-full" style={{ height }} aria-hidden />;
}
