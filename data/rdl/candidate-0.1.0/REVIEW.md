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

1. **Two programs agree.** Each answer was computed twice, in different languages with different methods. The largest difference is 2e-55. That is far better than needed: the limits used for the fits are 1e-8 m and 1e-8 rad. Both programs were written in this project and follow the same description, so a mistake in that description would be in both. This is the main thing to be sure of.
2. **Our fits refuse 4 of the 64.** These are the circle and the sphere with points on only 5° and 10°. The fits are built to refuse less than 20°, because such a result would be unreliable. The other 60 pass, with deviations of at most 5e-13 m and 5e-12 rad.
   - If you keep the four, a kernel check against this release says "failed" until somebody rules that a refusal is right there.
   - If you delete their four lines (`cov5` and `cov10` of `circle3` and `sphere`) from `selection.txt`, the check can pass, but the release no longer shows that the fits refuse them.
   - **Suggestion: keep them,** and settle the rule first. Leaving out what our own program cannot answer would make the data look better than it is.
3. **What is missing.** There is only least squares. There is no minimum-zone, no free-form shape and no uncertainty result. Sizes are around 0.1 m. There is one line and one plane, and one case of each difficulty.
4. **The list.** [DATASETS.md](DATASETS.md) has origin, generator, precision and cross-check of each data set.

## How to check it yourself

This makes everything again and needs no trust in the files here. The last command prints nothing if all of it is the same.

```sh
cargo run --release -p fid-rdl-gen --bin fid-rdl-make -- draft --seed 20261222 --cases 1 --out /tmp/rdl/draft
python tools/rdl/cross_check.py /tmp/rdl/draft --out /tmp/rdl/oracle.json --jobs 4
cargo run --release -p fid-rdl-gen --bin fid-rdl-make -- candidate --seed 20261222 --cases 1 \
    --oracle /tmp/rdl/oracle.json --name rdl-release-0.1.0-candidate.1 --out /tmp/rdl/release
diff -r /tmp/rdl/release data/rdl/candidate-0.1.0/release
```

## If you agree

Freezing needs you in person: the system asks you to confirm. An agent or a script is refused. Use a project that is kept for reference data, and full paths.

```sh
fid rdl freeze-release --project <project> --confirm-human --name rdl-release-0.1.0 \
    --from <repository>/data/rdl/candidate-0.1.0/release \
    --select <repository>/data/rdl/candidate-0.1.0/selection.txt
```

Add `--dry-run` to see what would be stored without storing it. If you do not agree, do nothing. The candidate stays a candidate.
