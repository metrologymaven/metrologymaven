---
kind: video
title: Scan compared with nominal
summary: A made-up flanged hub turns once, coloured by how far a simulated scan of it lies from the nominal shape.
alt: A flanged hub with six bolt holes, coloured in blue, white and orange bands, beside a legend with the number of scan points in each band.
author: claude-code
disclosure: Synthetic part and scan with known errors.
example_project: flange-turntable
journal: journal/entries.jsonl
journal_sha256: 92c62baa06b812d88aa71aed60c9c332ccf3a04030bf06c3dfaef821902116b1
---
The part is a flanged hub with six bolt holes. We made it up for this video. The scan is simulated as well: the same shape, sampled at 60,274 other points, moved out of place, with random noise (0.003 mm standard deviation) and three errors we planted.

## What was planted

The flange is bent like a saddle, by 0.12 mm at its rim. The hub has a bump 0.18 mm high. The bore is 0.035 mm too large in radius, which shows as light blue because material is missing.

## What the software did

Commands of the `fid` program read the two 3MF files, fitted the scan to the nominal surface, measured the distance from every scan point to that surface, sorted the distances into the nine bands of the legend, and drew the 300 frames. The commands and their answers are in the ZIP.

The fit used all points, with the planted errors still in them. A best fit gives way a little to real errors: here it ends up to 0.007 mm from the true position, mostly because of the bump.

## How to read the picture

Each spot has the colour of the nearest measured point. The part is lit, so a colour looks darker where the surface turns away from you. The legend shows the exact colours. Nothing was drawn on the frames afterwards, and the published file is the recorded segment, byte for byte.

## How the result was checked

A separate script solves the same fit and counts the points in each band from the planted errors alone, without using the software. Its fit is within 0.001 mm of the software's. Where the software put the scan, every one of the 60,274 distances is within 0.001 mm of the exact one. The counts differ by about 15 of the 60,274 points, because the software measures to a fine triangle model of the part and a few points lie close to a band edge.

This shows that the comparison finds errors we know in a clean, made-up scan. It says nothing about real scanners or real parts. The software is not ready for measurement work.
