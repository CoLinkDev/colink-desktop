export type PopupPoint = { x: number; y: number }
export type PopupSize = { width: number; height: number }

export const POPUP_MARGIN = 20
export const POPUP_DRAG_THRESHOLD = 4

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value))

function popupTravel(viewport: PopupSize, popup: PopupSize, margin: number, bottomMargin = margin) {
  return {
    x: Math.max(0, viewport.width - 2 * margin - popup.width),
    y: Math.max(0, viewport.height - margin - bottomMargin - popup.height),
  }
}

export function popupPosition(
  fraction: PopupPoint,
  viewport: PopupSize,
  popup: PopupSize,
  margin = POPUP_MARGIN,
  bottomMargin = margin,
): PopupPoint {
  const travel = popupTravel(viewport, popup, margin, bottomMargin)
  return {
    x: clamp(Math.round(margin + clamp(fraction.x, 0, 1) * travel.x), margin, margin + travel.x),
    y: clamp(Math.round(margin + clamp(fraction.y, 0, 1) * travel.y), margin, margin + travel.y),
  }
}

export function dragPopup(
  fraction: PopupPoint,
  delta: PopupPoint,
  viewport: PopupSize,
  popup: PopupSize,
  margin = POPUP_MARGIN,
  bottomMargin = margin,
): PopupPoint {
  const travel = popupTravel(viewport, popup, margin, bottomMargin)
  // Preserve the anchor on an axis with no travel so it survives a later resize.
  return {
    x: clamp(fraction.x + (travel.x > 0 ? delta.x / travel.x : 0), 0, 1),
    y: clamp(fraction.y + (travel.y > 0 ? delta.y / travel.y : 0), 0, 1),
  }
}

export function isPopupDrag(delta: PopupPoint) {
  return Math.hypot(delta.x, delta.y) > POPUP_DRAG_THRESHOLD
}
