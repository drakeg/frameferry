#!/usr/bin/env bash
# Regenerate assets/icon.png (1024x1024): a film frame with a forward arrow on a blue gradient.
# Only needs ffmpeg; the PNG is committed so builds don't depend on this script.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p assets
holes=""
for x in 252 332 412 492 572 652 732; do
  holes+="drawbox=x=$x:y=306:w=36:h=16:color=white:t=fill,drawbox=x=$x:y=702:w=36:h=16:color=white:t=fill,"
done
ffmpeg -v error -y -f lavfi -i "color=c=black:s=1024x1024:d=1" -frames:v 1 -vf "format=rgba,\
geq=r='20+40*Y/H':g='90+80*Y/H':b='200-30*Y/H':a='if(lte(hypot(max(abs(X-511.5)-332\,0)\,max(abs(Y-511.5)-332\,0))\,180)\,255\,0)',\
drawbox=x=232:y=292:w=560:h=440:color=white@0.95:t=fill,\
drawbox=x=262:y=342:w=500:h=340:color=0x1f6fb0:t=fill,\
drawbox=x=232:y=298:w=560:h=32:color=0x0b2a4a:t=fill,\
drawbox=x=232:y=694:w=560:h=32:color=0x0b2a4a:t=fill,\
${holes}\
drawbox=x=372:y=480:w=200:h=64:color=0xffc845:t=fill,\
drawbox=x=572:y=440:w=40:h=144:color=0xffc845:t=fill,\
drawbox=x=612:y=470:w=30:h=84:color=0xffc845:t=fill,\
drawbox=x=642:y=496:w=20:h=32:color=0xffc845:t=fill" \
  assets/icon.png
echo "wrote assets/icon.png"
