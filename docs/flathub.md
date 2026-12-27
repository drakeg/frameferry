# Submitting to Flathub

Status: the app side is ready once `v0.5.0` is tagged. The submission itself has to be done by a person, see below. Rules checked on 2026-12-26 at [Requirements](https://docs.flathub.org/docs/for-app-authors/requirements) and [Submission](https://docs.flathub.org/docs/for-app-authors/submission).

## What Flathub's AI policy means here

- The Flathub **manifest must not contain AI-generated or AI-assisted content**, even if disclosed. `packaging/flatpak/io.github.drakeg.FrameFerry.yml` was written with an AI assistant: it is for this repository's own builds and CI only. **Don't copy it into the submission.** Write that manifest by hand from the Flatpak documentation.
- **AI tools must not** open the submission PR or write its commits, description or review replies.
- AI-generated parts of the app must be **disclosed**, with which parts and roughly how much. For FrameFerry that covers the source code, tests, documentation, store listing and icon scripts: check the history and state it in your own words.

## Done in this repository

- [x] App ID `io.github.drakeg.FrameFerry` matches the GitHub repository's owner
- [x] Store listing (`packaging/flatpak/io.github.drakeg.FrameFerry.metainfo.xml`): description, screenshots linked to a tag, brand colors, release notes, developer, content rating; validated in CI
- [x] Desktop file validated in CI; 256x256 icon
- [x] File dialogs go through the desktop portal
- [x] The default output folder follows the desktop's own Videos folder, also when it has another name

## Left for the owner

1. Tag `v0.5.0`. The screenshot links in the store listing only work after that.
2. Write the manifest by hand, using the tag and its commit as the source. Flathub also wants each module's license file installed to `$FLATPAK_DEST/share/licenses/$FLATPAK_ID`.
3. Keep permissions minimal and be ready to explain each one. FrameFerry needs: window and GPU access; USB for iPhones (gphoto2); the Videos folder to save to. `--filesystem=home` will be questioned. Without it, dropped files from other folders can't be read, and files saved outside the allowed folders are lost when the app closes, so test the default output folder first.
4. Test and lint:

   ```bash
   flatpak install -y flathub org.flatpak.Builder
   flatpak run --command=flathub-build org.flatpak.Builder --install io.github.drakeg.FrameFerry.yml
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest io.github.drakeg.FrameFerry.yml
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo repo
   ```

5. Import from a real iPhone with the installed Flatpak.
6. Fork `flathub/flathub` with all branches, branch off `new-pr`, and open the PR against `new-pr`.
