# Notes for agents working on teeka

## Review guidelines

Report every issue you find in this pass, not just the most severe; there
may be no later pass. Start each finding with its class (for example
"Class: a git state the inventory misses", "Class: a crash between two
writes", "Class: a value read from an editable file without checking it")
and sweep every changed file for other instances of that class before
posting. Give each instance its own finding under the same class name, so
findings of one class read together.
