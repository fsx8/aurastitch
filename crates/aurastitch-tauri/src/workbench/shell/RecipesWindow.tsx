import React from "react";
import { useTr } from "../../i18n";
import { useAppStore } from "../../app/store";
import { useShallow } from "zustand/react/shallow";
import { appInvoke } from "../../runtime";
import { pickSaveFile } from "../../tauriDialogs";
import type { ApplyRecipeResponse } from "../../app/types";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Recipes window: the old Project Assistant landing surface's
 * recipes block rehosted under Tools ▸ AuraStitch ▸ Recipes — content
 * unchanged (file-path apply + builtin apply/export + explanation). It rides the
 * transient PtWindow frame like the Help/Recovery windows.
 */
export function RecipesWindow(props: {
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
}) {
  const tr = useTr();
  const {
    projectPath,
    builtinRecipes,
    recipeFilePath,
    recipeLastChanged,
    applyProjectState,
    setError,
    setRecipeFilePath,
    setRecipeLastChanged,
  } = useAppStore(
    useShallow((store) => ({
      projectPath: store.projectState?.project_path ?? null,
      builtinRecipes: store.builtinRecipes,
      recipeFilePath: store.recipeFilePath,
      recipeLastChanged: store.recipeLastChanged,
      applyProjectState: store.applyProjectState,
      setError: store.setError,
      setRecipeFilePath: store.setRecipeFilePath,
      setRecipeLastChanged: store.setRecipeLastChanged,
    }))
  );

  const onApplyRecipeFile = async () => {
    setError(null);
    try {
      const response = await appInvoke<ApplyRecipeResponse>("project_apply_recipe_file", {
        recipe_path: recipeFilePath,
      });
      applyProjectState(response.state);
      setRecipeLastChanged(
        response.changed.length > 0
          ? `Applied ${response.recipe_id}: ${response.changed.join(", ")}`
          : `Applied ${response.recipe_id}: (no changes)`
      );
    } catch (error) {
      setError(String(error));
    }
  };

  const onApplyBuiltinRecipe = async (id: string) => {
    setError(null);
    try {
      const response = await appInvoke<ApplyRecipeResponse>("project_apply_builtin_recipe", {
        recipe_id: id,
      });
      applyProjectState(response.state);
      setRecipeLastChanged(
        response.changed.length > 0
          ? `Applied ${response.recipe_id}: ${response.changed.join(", ")}`
          : `Applied ${response.recipe_id}: (no changes)`
      );
    } catch (error) {
      setError(String(error));
    }
  };

  const onExportBuiltinRecipe = async (id: string) => {
    const suggested = projectPath
      ? projectPath.replace(/project\.json$/i, `recipe.${id}.json`)
      : `recipe.${id}.json`;
    const outPath = await pickSaveFile({
      title: tr("Export recipe"),
      defaultPath: suggested,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (!outPath || !outPath.trim()) return;
    setError(null);
    try {
      await appInvoke<void>("recipe_export_builtin", { id, out_path: outPath.trim() });
      setRecipeLastChanged(`Exported ${id} to ${outPath.trim()}`);
    } catch (error) {
      setError(String(error));
    }
  };

  return (
    <PtWindow
      id="recipes"
      title={tr("Recipes")}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="flex flex-col gap-3 p-3 text-sm" data-testid="recipes-window">
        <div className="pt-field-label">
          {tr("Apply a preset with an explanation. Reversible via Undo.")}
        </div>

        <div className="flex items-center gap-2">
          <input
            className="pt-input min-w-0 flex-1"
            value={recipeFilePath}
            onChange={(e) => setRecipeFilePath(e.target.value)}
            placeholder="/abs/path/to/recipe.json"
            aria-label={tr("Recipe file path")}
          />
          <PtButton
            disabled={recipeFilePath.trim().length === 0}
            onClick={() => void onApplyRecipeFile()}
          >
            {tr("Apply file")}
          </PtButton>
        </div>

        {builtinRecipes.length === 0 ? (
          <div className="text-xs opacity-60">{tr("(no recipes available)")}</div>
        ) : (
          <div className="flex flex-col gap-3">
            {builtinRecipes.map((recipe) => (
              <div
                key={recipe.id}
                className="rounded border border-[var(--pt-separator)] p-3"
              >
                <div className="flex items-center gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-semibold">{recipe.name}</div>
                    {recipe.description ? (
                      <div className="truncate text-xs opacity-60">{recipe.description}</div>
                    ) : null}
                  </div>
                  <PtButton onClick={() => void onApplyBuiltinRecipe(recipe.id)}>
                    {tr("Apply")}
                  </PtButton>
                  <PtButton onClick={() => void onExportBuiltinRecipe(recipe.id)}>
                    {tr("Export")}
                  </PtButton>
                </div>
                <div className="mt-2 whitespace-pre-wrap text-xs opacity-80">
                  {recipe.explanation_md}
                </div>
              </div>
            ))}
          </div>
        )}

        {recipeLastChanged ? (
          <div className="border-t border-[var(--pt-separator)] pt-2 text-xs opacity-80">
            {recipeLastChanged}
          </div>
        ) : null}
      </div>
    </PtWindow>
  );
}
