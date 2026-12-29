# Editor guides

Which preset to pick and how to bring the files in. The `editor` preset works almost everywhere; the pages below say when another one is better.

| Editor | Preset | Guide |
| --- | --- | --- |
| DaVinci Resolve (macOS) | `editor` or `prores` | [davinci-resolve.md](davinci-resolve.md) |
| DaVinci Resolve free (Linux) | `dnxhr` | [davinci-resolve.md](davinci-resolve.md) |
| Adobe Premiere Pro | `editor` or `prores` | [premiere-pro.md](premiere-pro.md) |
| Final Cut Pro | `prores` | [final-cut-pro.md](final-cut-pro.md) |
| iMovie | `compat` | [imovie.md](imovie.md) |
| CapCut | `editor` or `shorts` | [capcut.md](capcut.md) |
| Filmora | `editor` | [filmora.md](filmora.md) |
| Kdenlive | `editor` or `dnxhr` | [kdenlive.md](kdenlive.md) |
| Shotcut | `editor` | [shotcut.md](shotcut.md) |

## Before you start, for every editor

1. Connect the phone or camera by USB, or insert the memory card. On Android, choose *File transfer* or *PTP* in the USB notification. On an iPhone, set **Settings → Photos → Transfer to Mac or PC → Keep Originals** (the exact place differs between iOS versions).
2. In FrameFerry, click **Import from Device…**, tick what you want and click **Import**.
3. Optional: **More → Trim…** keeps part of a clip, **More → Join with the video above** makes one file out of several.
4. Pick the preset and click **Convert**.

**Project frame rate:** FrameFerry gives every clip a constant, standard rate (24, 25, 30, 60, …). Set the project to the rate of most of your clips.

**Slo-mo:** clips stay at 120 or 240 fps, so slow them down in the editor. If yours can't, choose *Slow motion (30 fps)* in FrameFerry.

**HDR:** clips become SDR, which looks the same everywhere. Tick *Keep HDR video* only for an HDR project.

Menu names change between versions of the editors. If a step doesn't match, [open an issue](https://github.com/drakeg/frameferry/issues/new).
