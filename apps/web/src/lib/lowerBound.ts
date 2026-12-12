/** The first element satisfying a monotone predicate, or the length if none does. */
export function lowerBound<T>(items: readonly T[], matches: (item: T) => boolean): number {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const middle = low + Math.floor((high - low) / 2);
    if (matches(items[middle]!)) high = middle;
    else low = middle + 1;
  }
  return low;
}
