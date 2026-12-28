import React from "react";
import { revokePreviewUrl } from "../../runtime";

/**
 * State slot holding one preview URL.
 *
 * Assigning a URL revokes the previous blob URL (data URLs are never revoked),
 * and the live URL is revoked when the owning component unmounts, so every
 * `URL.createObjectURL` the preview seam creates is paired with a cleanup.
 * Bookkeeping lives in a ref (not effect deps) so React StrictMode's
 * double-invoked mount effects cannot revoke a URL that is still rendered.
 */
export function usePreviewUrlSlot(): {
  url: string | null;
  assign: (next: string | null) => void;
} {
  const [url, setUrl] = React.useState<string | null>(null);
  const urlRef = React.useRef<string | null>(null);
  const assign = React.useCallback((next: string | null) => {
    const previous = urlRef.current;
    urlRef.current = next;
    if (previous && previous !== next) revokePreviewUrl(previous);
    setUrl(next);
  }, []);
  React.useEffect(() => {
    return () => {
      revokePreviewUrl(urlRef.current);
      urlRef.current = null;
    };
  }, []);
  return { url, assign };
}
