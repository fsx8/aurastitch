import { appPreviewImage, revokePreviewUrl } from "../../../../app/runtime";
import { usePreviewUrlSlot } from "../../../../app/hooks/usePreviewUrlSlot";
import React from "react";

type VignetteCurvePreviewProps = {
  lensGroupId: string;
};

export function VignetteCurvePreview({ lensGroupId }: VignetteCurvePreviewProps) {
  const { url, assign } = usePreviewUrlSlot();

  React.useEffect(() => {
    let cancelled = false;
    appPreviewImage("vignetting_get_preview", { lens_group_id: lensGroupId })
      .then((res) => {
        if (cancelled) {
          // Superseded while in flight: nobody renders this URL.
          revokePreviewUrl(res.url);
          return;
        }
        assign(res.url);
      })
      .catch(() => {
        if (!cancelled) assign(null);
      });
    return () => {
      cancelled = true;
    };
  }, [assign, lensGroupId]);

  if (!url) return null;

  return (
    <div className="overflow-hidden rounded-md border border-base-300 bg-neutral">
      <div className="px-2 py-1 text-[9px] text-neutral-content/70">Lens Group: {lensGroupId}</div>
      <img src={url} className="block h-10 w-full" alt="vignette curve" />
    </div>
  );
}
