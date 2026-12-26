import React from "react";
import { usePreviewUrlSlot } from "../../../../app/hooks/usePreviewUrlSlot";
import { appPreviewImage, revokePreviewUrl } from "../../../../app/runtime";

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
    <div className="border-base-300 bg-neutral overflow-hidden rounded-md border">
      <div className="text-neutral-content/70 px-2 py-1 text-[9px]">Lens Group: {lensGroupId}</div>
      <img src={url} className="block h-10 w-full" alt="vignette curve" />
    </div>
  );
}
