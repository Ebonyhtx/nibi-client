/**
 * Decentralized Route B: embedded hosted OAuth webview gate is retired.
 * Kept as a no-op export for API compatibility with existing callers.
 */
export function NibiAuthWebviewDialog(_props: {
  authorizeUrl: string;
  onCancel: () => void;
}) {
  return null;
}
