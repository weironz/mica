/**
 * Minimal cross-browser WebExtension API facade (Chrome, Edge, Firefox MV3).
 * Keeps zero heavy polyfill runtime overhead.
 */

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function getExtApi(): any {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const g = globalThis as any;
  if (g.browser && g.browser.runtime) return g.browser;
  if (g.chrome && g.chrome.runtime) return g.chrome;
  return null;
}

export function runtimeUrl(path: string): string {
  const api = getExtApi();
  if (!api?.runtime?.getURL) return path;
  return api.runtime.getURL(path);
}

/**
 * Normalize an http(s) URL into a Manifest V3 host permission origin pattern:
 * `https://mica.example.com:8443/path` -> `https://mica.example.com:8443/*`
 */
export function originPatternFromUrl(rawUrl: string): string | null {
  try {
    const parsed = new URL(rawUrl.trim());
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
    return `${parsed.origin}/*`;
  } catch {
    return null;
  }
}

export async function hasOriginPermission(originPattern: string): Promise<boolean> {
  const api = getExtApi();
  if (!api?.permissions?.contains) return false;
  try {
    return Boolean(await api.permissions.contains({ origins: [originPattern] }));
  } catch {
    return false;
  }
}

export async function requestOriginPermission(originPattern: string): Promise<boolean> {
  const api = getExtApi();
  if (!api?.permissions?.request) return false;
  try {
    return Boolean(await api.permissions.request({ origins: [originPattern] }));
  } catch {
    return false;
  }
}

export async function sendRuntimeMessage<T>(message: unknown): Promise<T> {
  const api = getExtApi();
  if (!api?.runtime?.sendMessage) {
    throw new Error('扩展运行时不可用');
  }
  return (await api.runtime.sendMessage(message)) as T;
}

export async function getActiveTab(): Promise<{ id: number; url?: string; title?: string } | null> {
  const api = getExtApi();
  if (!api?.tabs?.query) return null;
  const tabs = await api.tabs.query({ active: true, currentWindow: true });
  const tab = tabs?.[0];
  if (!tab || typeof tab.id !== 'number') return null;
  return { id: tab.id, url: tab.url, title: tab.title };
}

export async function openUrlInNewTab(url: string): Promise<void> {
  const api = getExtApi();
  if (api?.tabs?.create) {
    await api.tabs.create({ url });
  } else if (typeof window !== 'undefined') {
    window.open(url, '_blank', 'noopener,noreferrer');
  }
}
