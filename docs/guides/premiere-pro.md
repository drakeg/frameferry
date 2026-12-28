# Adobe Premiere Pro

**Preset:** `editor`. Use `prores` for heavy grading, or when 4K clips stutter on an older computer (the files are much bigger).

1. Convert with the preset above.
2. **File → Import** and choose the converted files.
3. Drag the first clip onto an empty timeline: the sequence takes over its size and frame rate.

**Proxies:** tick **Make edit proxies** in FrameFerry (`--proxies`). In the Project panel, select the clips, right-click, **Proxy → Attach Proxies…** and choose the file from the `Proxy` folder. Switch with the **Toggle Proxies** button under the program monitor. Premiere only accepts proxies with the same number of audio channels as the clip.

**Vertical video:** `shorts` gives finished 1080x1920 clips, with a blurred background behind landscape ones.
