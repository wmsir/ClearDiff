/**
 * Dynamically clamps an open anchored popover inside the current viewport so
 * wrapped toolbar buttons can never clip off either the left or right edge
 * regardless of viewport width, OS font metrics, or RTL direction.
 */
export function clampPopoverToViewport(el: HTMLElement | null, margin = 12): void {
  if (!el || typeof window === 'undefined') return;
  el.style.transform = '';
  const rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return;

  const vw = window.innerWidth;
  const vh = window.innerHeight;
  let dx = 0;
  if (rect.right > vw - margin) {
    dx = vw - margin - rect.right;
  }
  if (rect.left + dx < margin) {
    dx = margin - rect.left;
  }
  if (dx !== 0) {
    el.style.transform = `translateX(${Math.round(dx)}px)`;
  }

  const availHeight = Math.max(160, vh - rect.top - margin);
  if (rect.bottom > vh - margin) {
    el.style.maxHeight = `${Math.floor(availHeight)}px`;
    el.style.overflowY = 'auto';
  }
}
