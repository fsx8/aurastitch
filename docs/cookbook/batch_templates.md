# Batch + templates + recipes

App version: 0.1.0

Templates capture reusable settings (output, photometric, editor defaults, lens groups).

Recipes are explainable, versioned templates intended for quick changes and onboarding.

## CLI: templates

```bash
aurastitch template new --out template.json --name "my-template"
aurastitch template apply --template template.json --project project.json
```

## CLI: recipes

List built-ins:

```bash
aurastitch recipe list-builtin
```

Export a built-in recipe and apply it with a reversible backup:

```bash
aurastitch recipe export-builtin --id fast_preview --out fast_preview.recipe.json
aurastitch recipe apply --recipe fast_preview.recipe.json --project project.json
```

## CLI: sample pack

```bash
aurastitch sample smoke-pack-tiny --out-dir ./aurastitch-smoke-pack
```

## In-app

- Setup workspace: `Offline tutorial`
- Setup workspace: `Recipes` (Apply / Export / Apply file)

![Setup workspace mock](assets/assistant_tab.svg)
