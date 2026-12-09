/** The end of a list that has more: a button for the next page. */
export function More({ list, label = 'Show more' }) {
  if (!list.more) return null;
  return (
    <div class="more-row">
      <button type="button" class="ghost" disabled={list.busy} onClick={list.loadMore} aria-busy={list.busy}>{list.busy ? 'Loading…' : label}</button>
    </div>
  );
}
