# Test fixtures

`iphone-dolby-vision.json` and `iphone-cinematic.json` are **synthetic** `ffprobe -show_streams`
outputs modelled on iPhone HDR (Dolby Vision profile 8.4, HLG base layer) and Cinematic-mode clips.
In the Cinematic fixture the low-res disparity track is deliberately stream 0 so the
main-track selection is exercised. Replace them with real captures once the Sprint 2 real-device
run is done (`ffprobe -v error -print_format json -show_streams IMG_xxxx.MOV`).
