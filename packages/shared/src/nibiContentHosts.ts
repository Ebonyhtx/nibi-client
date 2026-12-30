/**
 * Decentralized Route B: no built-in centralized content hosts.
 */
export const NIBI_PRIMARY_CONTENT_HOSTS = new Set<string>();

export function isNibiPrimaryContentUrl(raw: string): boolean {
  if (NIBI_PRIMARY_CONTENT_HOSTS.size === 0) return false;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  return NIBI_PRIMARY_CONTENT_HOSTS.has(url.hostname);
}
