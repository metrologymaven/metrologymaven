---
kind: tutorial
example_project: demo
journal: journal.txt
journal_sha256: ef0982167233d7286eb414194b5300592143b80a6d1042008dcded40bd161523
verified_release: v0.2.0
app: report
duration_min: 10
prerequisites:
  release: v0.2.0
  example_project: demo
  hardware_profile: laptop
---
# Report

~~~sh step
fid demo
~~~

~~~text expected
wrong
~~~
