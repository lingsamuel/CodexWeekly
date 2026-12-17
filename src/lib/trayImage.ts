export const TRAY_IMAGE_SIZE = 64;
const svgNamespace = 'http://www.w3.org/2000/svg';

export function trayPercent(value: number | undefined): number | undefined {
  return value === undefined || !Number.isFinite(value) ? undefined : Math.round(Math.max(0, Math.min(100, value)));
}

/** 托盘沿用原始主窗口。浮窗可能只显示短窗，甚至已耗尽，不能直接复制它的余量弧。 */
export function serializeTraySvg(source: SVGSVGElement, value: number | undefined, stale: boolean): string {
  const clone = source.cloneNode(true) as SVGSVGElement;
  clone.querySelector('.ring-arc--short')?.remove();
  clone.querySelector('.ring-window-scale')?.remove();
  clone.setAttribute('xmlns', svgNamespace);
  clone.setAttribute('width', String(TRAY_IMAGE_SIZE));
  clone.setAttribute('height', String(TRAY_IMAGE_SIZE));
  clone.querySelector('.ring-value')?.remove();
  const track = clone.querySelector<SVGCircleElement>('.ring-track')!;
  const style = getComputedStyle(source.querySelector('.ring-arc--primary .ring-track')!);
  track.setAttribute('pathLength', '100');
  track.setAttribute('transform', 'rotate(-90 84 84)');
  track.removeAttribute('stroke-dasharray');
  track.setAttribute('fill', style.fill);
  track.setAttribute('stroke', style.stroke);
  track.setAttribute('stroke-width', String(Math.max(12, parseFloat(style.strokeWidth) * 2)));
  if (value !== undefined && value > 0) {
    const arc = track.cloneNode(true) as SVGCircleElement;
    arc.setAttribute('class', 'ring-value');
    arc.setAttribute('stroke', `url(#${clone.querySelector('.ring-value-gradient')!.id})`);
    arc.setAttribute('stroke-linecap', 'round');
    arc.setAttribute('stroke-dasharray', `${value} 100`);
    arc.setAttribute('stroke-dashoffset', String(value - 100));
    arc.setAttribute('opacity', stale ? '.55' : '1');
    track.after(arc);
  }
  const text = document.createElementNS(svgNamespace, 'text');
  const rounded = trayPercent(value);
  text.textContent = rounded === undefined ? '—' : String(rounded);
  text.setAttribute('x', '84');
  text.setAttribute('y', '88');
  text.setAttribute('text-anchor', 'middle');
  text.setAttribute('dominant-baseline', 'central');
  text.setAttribute('font-family', 'Arial, sans-serif');
  text.setAttribute('font-size', rounded === 100 ? '70' : '82');
  text.setAttribute('font-weight', '700');
  text.setAttribute('fill', '#365b45');
  clone.append(text);
  return new XMLSerializer().serializeToString(clone);
}

function abortError(): DOMException {
  return new DOMException('托盘图像渲染已取消', 'AbortError');
}

/** 异步资源始终释放；取消后的旧快照不能覆盖新托盘状态。 */
export async function renderTrayImage(source: SVGSVGElement, value: number | undefined, stale: boolean, signal?: AbortSignal): Promise<Uint8ClampedArray> {
  if (signal?.aborted) throw abortError();
  await document.fonts.load('700 82px Arial');
  if (signal?.aborted) throw abortError();
  const url = URL.createObjectURL(new Blob([serializeTraySvg(source, value, stale)], { type: 'image/svg+xml;charset=utf-8' }));
  const image = new Image();
  try {
    await new Promise<void>((resolve, reject) => {
      const abort = () => { image.src = ''; reject(abortError()); };
      image.onload = () => { signal?.removeEventListener('abort', abort); resolve(); };
      image.onerror = () => { signal?.removeEventListener('abort', abort); reject(new Error('无法渲染托盘额度图像。')); };
      signal?.addEventListener('abort', abort, { once: true });
      image.src = url;
    });
    if (signal?.aborted) throw abortError();
    const canvas = document.createElement('canvas');
    canvas.width = TRAY_IMAGE_SIZE;
    canvas.height = TRAY_IMAGE_SIZE;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    if (!context) throw new Error('当前图形环境无法生成托盘图像。');
    context.drawImage(image, 0, 0, TRAY_IMAGE_SIZE, TRAY_IMAGE_SIZE);
    return context.getImageData(0, 0, TRAY_IMAGE_SIZE, TRAY_IMAGE_SIZE).data;
  } finally {
    image.onload = null;
    image.onerror = null;
    URL.revokeObjectURL(url);
  }
}
