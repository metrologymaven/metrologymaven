# Review sheet: reference data 0.1.0

**This is a candidate. Nobody has approved it, and nothing depends on it yet.** It waits for a person to read this page and decide.

## What it is

64 point sets of circles, spheres, cylinders, cones, one line and one plane. For each, the exact best-fit answer is known to 50 digits. The program's own fits are measured against these answers.

All of it was made by this project's own generator. It has no measured data, no customer data and nothing from NIST, PTB or TraCIM. The licence is CC-BY-4.0.

## What freezing means

- The list of data sets gets the name `rdl-release-0.1.0` and one checksum. **It can never be changed or withdrawn.** A mistake is corrected by a new release with a new number.
- You say, under your name, that these answers are right. The journal keeps who said it and when.
- A later kernel release can then refer to this checksum. That is one of the steps before uncertainty models can be stored and evaluated.
- It does **not** say that the program is accurate, and it is no certificate. No outside body has checked it.

## What to look at

1. **Two programs agree.** Each answer was computed twice, in different languages with different methods. The largest difference is 2e-55. That is far better than needed: the limits used for the fits are 1e-8 m, 1e-8 rad and, for the residual, 1e-9 m. Both programs were written in this project and follow the same description, so a mistake in that description would be in both. This is the main thing to be sure of.
2. **Our fits refuse 5 of the 64.** These are the circle and the sphere with points on only 5° and 10°, and the cylinder with points on 5°. The fits of circle and sphere are built to refuse points on a small angle, because such a result would be unreliable. In this check the limit is 20°. The fit commands that people use are stricter and refuse below 30°. The cylinder fit looks at which other cylinders the points allow, if a real part can have a form of 0.02 mm. On 5° their radii differ by more than a quarter, and it refuses; on 10° it answers, says that it is in doubt, and passes. In all, 59 pass, with deviations of at most 5e-13 m and 5e-12 rad.
   - The self-test of the program has these five refusals written down with their reason. It counts them on their own and answers "passed except stated refusals": not "passed" and not "failed". Any other refusal is a failure. If this version of the fits answers one of the five, that is an error, even if the answer is right: the fit has then lost its check. A later version of a fit needs its own entry.
   - The longer report on a release of the calculations does not have that yet. With these five it says "failed".
   - If you leave them out (copy `selection.txt` to another place and delete the lines with `cov5` and `cov10` of `circle3` and `sphere` and with `cov5` of `cylinder` there), both checks can pass, but the release no longer shows that the fits refuse them.
   - **Question for you: is it acceptable that a frozen set has five cases that our own fits refuse?** The suggestion is yes, keep them. Leaving out what our own program cannot answer would make the data look better than it is.
3. **What is missing.** There is only least squares. There is no minimum-zone, no free-form shape and no uncertainty result. Most parts are 0.1 to 0.3 m across. The smallest set of points is 6 mm, and two slender cones are 0.5 m and 4 m long. Nothing is larger or as small as a millimetre. There is one line and one plane, and one case of each difficulty.
4. **The list.** [DATASETS.md](DATASETS.md) has origin, generator, precision and cross-check of each data set.

## How to check it yourself

This makes the data again and needs no trust in the files here. The last two commands print nothing if the data are the same and the list and the table belong to them.

```sh
cargo run --release -p fid-rdl-gen --bin fid-rdl-make -- draft --seed 20261222 --cases 1 --out /tmp/rdl/draft
python tools/rdl/cross_check.py /tmp/rdl/draft --out /tmp/rdl/oracle.json --jobs 4
cargo run --release -p fid-rdl-gen --bin fid-rdl-make -- candidate --seed 20261222 --cases 1 \
    --oracle /tmp/rdl/oracle.json --name rdl-release-0.1.0-candidate.1 --out /tmp/rdl/release
diff -r /tmp/rdl/release data/rdl/candidate-0.1.0/release
python tools/rdl/candidate_sheet.py data/rdl/candidate-0.1.0 --check
```

## If you agree

**This is not possible yet.** Only a person can freeze, so the program has to be sure that one is there. It has no way to ask the operating system for that yet, and refuses everybody. It also has no command to create the project that keeps the record. For now, say what you decided, and nothing is stored.

When both exist, this will be the command, with full paths:

```sh
fid rdl freeze-release --project <project> --confirm-human --name rdl-release-0.1.0 \
    --from <repository>/data/rdl/candidate-0.1.0/release \
    --source-digest sha256:37eb8737511982336293d37cff51128bbe260fa75156bdb5ad45e6bb7e2c2095 \
    --result-digest sha256:bdd050964ed6cb28aac126fc93ba1dca79fabaa7aa1fd069f028e367a57a00fc \
    --select <repository>/data/rdl/candidate-0.1.0/selection.txt
```

The source digest is that of this candidate. If the folder has other data, nothing is frozen. The result digest is that of the release that comes out, with this name and all 64 data sets. With another selection or name nothing is frozen. If you leave cases out, ask for a new sheet with its own digest.

If you do not agree, do nothing. The candidate stays a candidate.
