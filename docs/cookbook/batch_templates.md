# Batch + templates + recipes

App version: 0.1.0

Templates capture reusable settings (output, photometric, editor defaults, lens groups).

Recipes are explainable, versioned templates intended for quick changes and onboarding.

## CLI: templates

```bash
panobella-cli template new --out template.json --name "my-template"
panobella-cli template apply --template template.json --project project.json
```

## CLI: recipes

List built-ins:

```bash
panobella-cli recipe list-builtin
```

Export a built-in recipe and apply it with a reversible backup:

```bash
panobella-cli recipe export-builtin --id fast_preview --out fast_preview.recipe.json
panobella-cli recipe apply --recipe fast_preview.recipe.json --project project.json
```

## CLI: sample pack

```bash
panobella-cli sample smoke-pack-tiny --out-dir ./panobella-smoke-pack
```

## In-app

- Setup workspace: `Offline tutorial`
- Setup workspace: `Recipes` (Apply / Export / Apply file)

In the new main window, `Recipes…` is in the Panobella menu; the offline tutorial is in the old panels only.

![Setup workspace mock](assets/assistant_tab.svg)
