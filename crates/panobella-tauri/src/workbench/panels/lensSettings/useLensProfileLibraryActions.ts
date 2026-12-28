import React from "react";
import { appInvoke } from "../../../app/runtime";
import type { LensProfileV1, ProjectStateResponse } from "../../../app/types";
import { pickOpenFile, saveFileOrType } from "../../../tauriDialogs";
import { errorMessage, profileDisplayName, type LensProfilesActionBase } from "./actionsShared";

type UseLensProfileLibraryActionsOptions = LensProfilesActionBase & {
  selectedProfile: LensProfileV1 | null;
  createFromLensGroupId: string;
  createFromLensGroupName: string;
  setCreateFromLensGroupError: (value: string | null) => void;
  setCreateFromLensGroupOpen: (value: boolean) => void;
  setSelectedId: (value: string | null) => void;
};

export function useLensProfileLibraryActions(options: UseLensProfileLibraryActionsOptions) {
  const handleCreateFromLensGroup = React.useCallback(async () => {
    const lensGroupId = options.createFromLensGroupId.trim();
    const name = options.createFromLensGroupName.trim();
    if (!lensGroupId) {
      options.setCreateFromLensGroupError(options.tr("Lens group is required"));
      return;
    }
    if (!name) {
      options.setCreateFromLensGroupError(options.tr("Profile name is required"));
      return;
    }

    options.setCreateFromLensGroupError(null);
    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_create_from_lens_group",
        {
          lens_group_id: lensGroupId,
          name,
          id: null,
        },
      );
      options.onUpdateState(nextState);
      options.setCreateFromLensGroupOpen(false);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleImportOpenCv = React.useCallback(async () => {
    const picked = await pickOpenFile({
      title: options.tr("Import OpenCV lens profile"),
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    const path = picked[0];
    if (!path) return;

    const name = await options.requestSingleField({
      title: options.tr("Import OpenCV"),
      label: options.tr("Profile name"),
      initialValue: "OpenCV import",
      validate: (value) => (!value.trim() ? options.tr("Name is required") : null),
      confirmText: options.tr("Import"),
    });
    if (!name) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_import_opencv",
        {
          input_path: path,
          name: name.trim(),
          id: null,
        },
      );
      options.onUpdateState(nextState);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleImportPanobellaExchange = React.useCallback(async () => {
    const picked = await pickOpenFile({
      title: options.tr("Import Panobella Exchange lens profile"),
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    const path = picked[0];
    if (!path) return;

    const nameOverride = await options.requestSingleField({
      title: options.tr("Import Panobella Exchange"),
      label: options.tr("Optional name override"),
      description: options.tr("Leave blank to keep the name from the file."),
      initialValue: "",
      confirmText: options.tr("Import"),
    });
    if (nameOverride === null) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_import_panobella_exchange",
        {
          input_path: path,
          name: nameOverride.trim().length > 0 ? nameOverride.trim() : null,
          id: null,
        },
      );
      options.onUpdateState(nextState);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleRemoveSelected = React.useCallback(async () => {
    if (!options.selectedProfile) return;

    const ok = await options.dialogs.confirm({
      title: options.tr("Remove lens profile"),
      message: options.tr("Remove lens profile '{name}' from this project?", {
        name: profileDisplayName(options.selectedProfile),
      }),
      danger: true,
      confirmText: options.tr("Remove"),
      cancelText: options.tr("Cancel"),
      defaultAction: "cancel",
    });
    if (!ok) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_lens_profile_remove", {
        profile_id: String(options.selectedProfile.id),
      });
      options.onUpdateState(nextState);
      options.setSelectedId(null);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleRenameSelected = React.useCallback(async () => {
    if (!options.selectedProfile) return;

    const name = await options.requestSingleField({
      title: options.tr("Rename lens profile"),
      label: options.tr("Profile name"),
      initialValue: String(options.selectedProfile.name ?? ""),
      validate: (value) => (!value.trim() ? options.tr("Name is required") : null),
      confirmText: options.tr("Rename"),
    });
    if (!name) return;

    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_lens_profile_rename", {
        profile_id: String(options.selectedProfile.id),
        name: name.trim(),
      });
      options.onUpdateState(nextState);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleExportSelectedPanobellaExchange = React.useCallback(async () => {
    if (!options.selectedProfile) return;

    const suggestedPath = `profile.${String(options.selectedProfile.id)}.panobella-lens-profile.json`;
    const outPath = await saveFileOrType(
      {
        title: options.tr("Export Panobella Exchange"),
        defaultPath: suggestedPath,
        filters: [{ name: "JSON", extensions: ["json"] }],
      },
      () =>
        options.requestSingleField({
          title: options.tr("Export Panobella Exchange"),
          label: options.tr("Output path"),
          initialValue: suggestedPath,
          validate: (value) => (!value.trim() ? options.tr("Path is required") : null),
          confirmText: options.tr("Export"),
        }),
    );
    if (!outPath || !outPath.trim()) return;

    options.onError(null);
    try {
      await appInvoke<void>("project_lens_profile_export_panobella_exchange", {
        profile_id: String(options.selectedProfile.id),
        out_path: outPath.trim(),
      });
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleExportSelectedOpenCv = React.useCallback(async () => {
    if (!options.selectedProfile) return;

    const suggestedPath = `profile.${String(options.selectedProfile.id)}.opencv.json`;
    const outPath = await saveFileOrType(
      {
        title: options.tr("Export OpenCV"),
        defaultPath: suggestedPath,
        filters: [{ name: "JSON", extensions: ["json"] }],
      },
      () =>
        options.requestSingleField({
          title: options.tr("Export OpenCV"),
          label: options.tr("Output path"),
          initialValue: suggestedPath,
          validate: (value) => (!value.trim() ? options.tr("Path is required") : null),
          confirmText: options.tr("Export"),
        }),
    );
    if (!outPath || !outPath.trim()) return;

    options.onError(null);
    try {
      await appInvoke<void>("project_lens_profile_export_opencv", {
        profile_id: String(options.selectedProfile.id),
        out_path: outPath.trim(),
      });
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  return {
    handleCreateFromLensGroup,
    handleImportOpenCv,
    handleImportPanobellaExchange,
    handleRemoveSelected,
    handleRenameSelected,
    handleExportSelectedPanobellaExchange,
    handleExportSelectedOpenCv,
  };
}
