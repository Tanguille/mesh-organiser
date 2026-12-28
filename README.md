# Mesh Organiser

Competes with your downloads folder for storing 3d models.

![Preview image](./readme/app.png)

## Install

Download the latest desktop edition from the [Releases](https://github.com/tanguille/mesh-organiser/releases/latest) page:

- **Windows** — .msi
- **macOS** — .dmg (aarch64/Arm and x64/Intel)
- **Linux** — .deb (Debian/Ubuntu), .rpm (Fedora/RHEL). Note: only slicers installed via Flatpak are supported.

## Install (Server)

Mesh Organiser is also available to be hosted as a website by making use of a server running Docker. See the [Web folder](./web/README.md) for server installation instructions.

## Site integrations

Note: To open 'Open in ...' links from these websites, you need to enable them in settings. By default they are disabled to not overwrite any integrations you may currently have.

### [Thingiverse](https://www.thingiverse.com/)

- Redirect 'Open in Cura' to app (see settings)
- Import .zip (models only)
  - Will automatically make group with .zip name

### [Printables](https://www.printables.com)

- Redirect 'Open in PrusaSlicer' (and other slicers) to app (see settings)
  - When using redirect from Printables, the link field is automatically filled (newer uploads only link to printables.com, as their download link doesn't name the model)
  - When using redirect from the built-in browser, the model page's tags become labels, like MakerWorld's
- Import .zip (models only)
  - Will automatically make group with .zip name

### [Makerworld](https://makerworld.com)

- Redirect 'Open in Bambu Studio' to app (see settings)
  - The link field is filled with the model's MakerWorld page
  - The page's tags become labels: a label whose name or keyword matches a tag is reused, otherwise a new label is created
- Ability to extract both model and thumbnail image (see settings)

## Structure breakdown

The app knows 4 layers of organisation:

- Model: A singular 3d model of any kind
- Group: A collection of 3d models with a strong relationship (like multiple parts of a bigger model)
  - Models can be moved between groups. A model belongs to at most one group.
- Label: A collection of 3d models with a weak relationship (like multiple models/groups of the same type; like 'wall art' or 'puzzle')
  - Labels thier contents can be edited at any time using the label dropdown menu on groups, models or a collection of models.
- Project: A collection of groups needed to complete a project. Also offers a folder to store instructions (.pdf), or other misc files.

## Additional features

- Compresses imported models to save disk space
- Hold Shift/Control to select multiple models or groups at once
- Import .step files (the desktop app renders thumbnails for STEP files up to 10 MB; set `max_size_model_step_preview` in the settings file for larger models)
- Import .gcode files
- Search Printables, MakerWorld, Thingiverse, Cults3D and other model sites at once from the import page, and import a result directly or open its page, depending on the site (see [docs/model-search.md](docs/model-search.md))
- Open slicer after importing from website (see settings, disabled by default)
- Supported slicers: PrusaSlicer, OrcaSlicer, Cura, Bambu Studio
  - Request more via the [Issues tab](https://github.com/tanguille/mesh-organiser/issues)
- Deduplicates imported models using a hash
  - Importing the same model twice will not duplicate it; it'll be registered as the same model

## Organising models

- Select models with a click, Control/Command-click, or Shift-click. In the grid, Control/Command-A selects loaded results, arrow keys move focus, and Escape clears the selection.
- Press Delete or choose **Move to trash** to trash selected models. Restore them from **Trash** if needed.
- Use **Move to group** in the model details or context menu, or drag selected models onto a group. Drag them onto a label to add that label; labels do not change group membership.
- Press F2 to rename a selected model or group. Open a group with Enter or a double-click.
- Empty groups are kept as destinations. Deleted groups can be restored from Trash; their models are kept and ungrouped.
- Desktop sync is currently unavailable. It stays off until it can handle deleted groups and conflicting edits safely.

## Credits

Originally developed by Sims. Forked by [Tanguille](https://github.com/tanguille)

- With development help from [dorkeline](https://github.com/dorkeline) and Ajadaz
- With testing help from atomique13, ioan18 and einso

Links:

- [Thumbnail Generator](https://github.com/tanguille/mesh-thumbnail)
- [Report an issue / Request a feature](https://github.com/tanguille/mesh-organiser/issues)
