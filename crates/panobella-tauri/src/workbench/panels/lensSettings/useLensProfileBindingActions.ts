import React from "react";
import { appInvoke } from "../../../app/runtime";
import type { LensGroupV1, LensProfileV1, ProjectStateResponse } from "../../../app/types";
import { errorMessage, profileDisplayName, type LensProfilesActionBase } from "./actionsShared";

type UseLensProfileBindingActionsOptions = LensProfilesActionBase & {
  profiles: LensProfileV1[];
  lensGroups: LensGroupV1[];
  availableLensGroupIds: string[];
  outOfSyncLensGroupIdList: string[];
  selectedProfile: LensProfileV1 | null;
};

export function useLensProfileBindingActions(options: UseLensProfileBindingActionsOptions) {
  const applyProfileToLensGroup = React.useCallback(
    async (args: {
      lensGroupId: string;
      profileId: string;
      locked: boolean;
      intrinsics: boolean;
      locksPriors: boolean;
      photometric: boolean;
    }) => {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_apply_to_lens_group",
        {
          lens_group_id: args.lensGroupId,
          profile_id: args.profileId,
          locked: args.locked,
          intrinsics: args.intrinsics,
          locks_priors: args.locksPriors,
          photometric: args.photometric,
        },
      );
      options.onUpdateState(nextState);
    },
    [options],
  );

  const handleApplySelectedToAll = React.useCallback(async () => {
    if (!options.selectedProfile || options.lensGroups.length === 0) return;

    const ok = await options.dialogs.confirm({
      title: options.tr("Apply profile to all lens groups"),
      message: options.tr(
        "Apply '{profile}' to {count} lens groups? This updates intrinsics, locks/priors, and photometric settings, may require re-optimizing alignment, and will refresh dependent caches on the next render.",
        { profile: profileDisplayName(options.selectedProfile), count: options.lensGroups.length },
      ),
      confirmText: options.tr("Apply to all"),
      cancelText: options.tr("Cancel"),
      defaultAction: "confirm",
    });
    if (!ok) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_apply_to_lens_groups",
        {
          lens_group_ids: options.availableLensGroupIds,
          profile_id: String(options.selectedProfile.id),
          locked: false,
          intrinsics: true,
          locks_priors: true,
          photometric: true,
        },
      );
      options.onUpdateState(nextState);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleReapplyOutOfSync = React.useCallback(async () => {
    if (options.outOfSyncLensGroupIdList.length === 0) return;

    const ok = await options.dialogs.confirm({
      title: options.tr("Reapply out-of-sync profiles"),
      message: options.tr(
        "Reapply current profile bindings to {count} out-of-sync lens groups? This will refresh those lens parameters, may require re-optimizing alignment, and will refresh dependent caches on the next render.",
        { count: options.outOfSyncLensGroupIdList.length },
      ),
      confirmText: options.tr("Reapply"),
      cancelText: options.tr("Cancel"),
      defaultAction: "confirm",
    });
    if (!ok) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_reapply_bindings",
        {
          lens_group_ids: options.outOfSyncLensGroupIdList,
        },
      );
      options.onUpdateState(nextState);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleApplyProfileToLensGroup = React.useCallback(
    async (lensGroupId: string, profileId: string, locked: boolean) => {
      const profileName =
        profileDisplayName(
          options.profiles.find((profile) => String(profile.id) === profileId) ?? null,
        ) || profileId;

      const ok = await options.dialogs.confirm({
        title: options.tr("Apply lens profile"),
        message: options.tr(
          "Apply profile '{profile}' to lens group {gid}? This updates intrinsics, locks/priors, and photometric settings, may require re-optimizing alignment, and will refresh dependent caches on the next render.",
          { profile: profileName, gid: lensGroupId },
        ),
        confirmText: options.tr("Apply"),
        cancelText: options.tr("Cancel"),
        defaultAction: "confirm",
      });
      if (!ok) return;

      options.onError(null);
      try {
        await applyProfileToLensGroup({
          lensGroupId,
          profileId,
          locked,
          intrinsics: true,
          locksPriors: true,
          photometric: true,
        });
      } catch (error: unknown) {
        options.onError(errorMessage(error));
      }
    },
    [applyProfileToLensGroup, options],
  );

  const handleReapplyLensGroupBinding = React.useCallback(
    async (lensGroupId: string) => {
      const ok = await options.dialogs.confirm({
        title: options.tr("Reapply lens profile"),
        message: options.tr(
          "Reapply the current binding to lens group {gid}? This refreshes lens parameters from the bound profile, may require re-optimizing alignment, and will refresh dependent caches on the next render.",
          { gid: lensGroupId },
        ),
        confirmText: options.tr("Reapply"),
        cancelText: options.tr("Cancel"),
        defaultAction: "confirm",
      });
      if (!ok) return;

      options.onError(null);
      try {
        const nextState = await appInvoke<ProjectStateResponse>(
          "project_lens_profile_reapply_bindings",
          {
            lens_group_ids: [lensGroupId],
          },
        );
        options.onUpdateState(nextState);
      } catch (error: unknown) {
        options.onError(errorMessage(error));
      }
    },
    [options],
  );

  const handleToggleLensGroupLock = React.useCallback(
    async (lensGroupId: string, profileId: string, locked: boolean) => {
      options.onError(null);
      try {
        await applyProfileToLensGroup({
          lensGroupId,
          profileId,
          locked,
          intrinsics: false,
          locksPriors: false,
          photometric: false,
        });
      } catch (error: unknown) {
        options.onError(errorMessage(error));
      }
    },
    [applyProfileToLensGroup, options],
  );

  return {
    handleApplySelectedToAll,
    handleReapplyOutOfSync,
    handleApplyProfileToLensGroup,
    handleReapplyLensGroupBinding,
    handleToggleLensGroupLock,
  };
}
