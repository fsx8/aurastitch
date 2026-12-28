import React from "react";
import type { CameraMetadataOverrideV1, ProjectImageV1 } from "../../../../app/types";
import { filterMetadataImages } from "../metadataFilters";

export function useMetadataFilters(
  images: ProjectImageV1[],
  lensGroupOverrides: Record<string, CameraMetadataOverrideV1 | null>,
) {
  const [metaFilterText, setMetaFilterText] = React.useState("");
  const [metaFilterMissing, setMetaFilterMissing] = React.useState(false);
  const [metaFilterOverrides, setMetaFilterOverrides] = React.useState(false);
  const [metaFilterDbMatched, setMetaFilterDbMatched] = React.useState(false);

  const displayedImages = React.useMemo(() => {
    return filterMetadataImages(images, lensGroupOverrides, {
      text: metaFilterText,
      missing: metaFilterMissing,
      overrides: metaFilterOverrides,
      dbMatched: metaFilterDbMatched,
    });
  }, [
    images,
    lensGroupOverrides,
    metaFilterDbMatched,
    metaFilterMissing,
    metaFilterOverrides,
    metaFilterText,
  ]);

  return {
    metaFilterText,
    setMetaFilterText,
    metaFilterMissing,
    setMetaFilterMissing,
    metaFilterOverrides,
    setMetaFilterOverrides,
    metaFilterDbMatched,
    setMetaFilterDbMatched,
    displayedImages,
  };
}
