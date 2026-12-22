---
kind: video
title: Scan compared with nominal
summary: A made-up flanged hub turns once, coloured by how far a simulated scan of it lies from the nominal shape.
alt: A flanged hub with six bolt holes, coloured in blue, white and orange bands, beside a legend with the number of scan points in each band.
author: claude-code
example_project: flange-turntable
journal: journal/entries.jsonl
journal_sha256: @@JOURNAL@@
---
The part is a flanged hub with six bolt holes. We made it up for this video. The scan is simulated as well: the same shape, sampled at 60,274 other points, moved out of place, with 0.003 mm of random noise and three errors we planted.

## What was planted

The flange is bent like a saddle, by 0.12 mm at its rim. The hub has a bump 0.18 mm high. The bore is 0.035 mm too large in radius, which shows as light blue because material is missing.

## What the software did

Eight commands of the `fid` program read the two 3MF files, placed the scan, measured the distance from every scan point to the nominal surface, sorted the distances into the nine bands of the legend, and drew the 300 frames. The commands and their answers are in the ZIP.

The scan was put in place by its known pose, given as numbers to `fid align create-frame`. It was not fitted by the software in this video.

## How to read the picture

Each spot has the colour of the nearest measured point. The part is lit, so a colour looks darker where the surface turns away from you. The legend shows the exact colours. Nothing was drawn on the frames afterwards, and the published file is the recorded segment, byte for byte.

## How the result was checked

A separate script works out the expected number of points in each band from the planted errors alone, without using the software. The two agree on all but about 4 of the 60,274 points. The software measures to a fine triangle model of the part, so a few points close to a band edge can differ.

This shows that the comparison finds errors we know in a clean, made-up scan. It says nothing about real scanners or real parts. The software is not ready for measurement work.
