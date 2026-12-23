---
kind: video
title: Scan compared with nominal
summary: A made-up flanged hub turns once, coloured by how far a simulated scan of it lies from the nominal shape.
alt: A flanged hub with six bolt holes, drawn in flat colours with dark outlines on light grey. Most of it is white. Four fields around the rim are orange and blue in turn, and the hub has a dark orange spot. A legend beside it gives the number of scan points in each band.
author: claude-code
disclosure: Synthetic part and scan with known errors.
example_project: flange-turntable
journal: journal/entries.jsonl
journal_sha256: e17f734686e234ffa925413333d4fc55beccc599bd3ed7098efec02c25cf8b36
---
The part is a flanged hub with six bolt holes. We made it up for this video. The scan is simulated as well: the same shape, sampled at 60,274 other points, moved out of place, with random noise (0.003 mm standard deviation) and three errors we planted.

## What was planted

The flange is bent like a saddle, by 0.12 mm at its rim. The hub has a bump 0.18 mm high. The bore is 0.035 mm too large in radius, which shows as light blue because material is missing.

## What the software did

A script ran the commands of the `fid` program, one after the other. They read the two 3MF files, fitted the scan to the nominal surface, measured the distance from every scan point to that surface, sorted the distances into the nine bands of the legend, and drew the 180 frames. The script, the commands and their answers are in the ZIP.

The fit used all points, with the planted errors still in them. A best fit gives way a little to real errors: here it ends up to 0.007 mm from the true position, because of the bump and the bent flange, about equally.

## How to read the picture

What you see is the scan, as small triangles between its points. Each triangle has the colour of the corner with the largest deviation, so a coloured area reaches a little further than the points in it. There is no light or shadow: a colour on the part is the colour in the legend. White means between 0.02 mm below and 0.02 mm above nominal.

The part turns once in 12 seconds. The bump is in view from about 1 to 6 seconds. "59 of 60 274 points beyond the scale" are those above +0.15 mm, all in the darkest orange. No tolerance was given, so the picture does not say whether the part is good or bad.

Nothing was drawn on the frames afterwards.

## How the result was checked

A separate script solves the same fit and counts the points in each band from the planted errors alone, without using the software. Its fit is within 0.001 mm of the software's. Where the software put the scan, every one of the 60,274 distances is within 0.001 mm of the exact one. The counts differ by about 15 of the 60,274 points, mostly because the two fits differ by up to 0.0007 mm and some points lie that close to a band edge.

This shows that the comparison finds errors we know in a clean, made-up scan. It says nothing about real scanners or real parts. The software is not ready for measurement work.
