# DaVinci Resolve

**Preset:** `dnxhr` on Linux with the free version, which can't read H.264/HEVC video or AAC sound. On macOS and in Studio, `editor` is smaller; `prores` plays more smoothly.

1. Convert with the preset above.
2. In Resolve, set the timeline frame rate first (**File → Project Settings → Master Settings**). It can't be changed once there are clips on a timeline.
3. On the **Media** page, drag the converted folder into the Media Pool.

**Slow playback:** tick **Make edit proxies** in FrameFerry (`--proxies`), then right-click the clips in the Media Pool, choose **Link Proxy Media…** and pick the matching files from the `Proxy` folder. On free Resolve for Linux use Resolve's own proxies instead: FrameFerry's are H.264.

**HDR:** *Keep HDR video* gives HLG or PQ clips; the project then needs color management set up for HDR.
