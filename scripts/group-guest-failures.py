"""Group the first failure per monomorphization in one or more survey CSV files."""
import argparse
from collections import Counter
import csv
from pathlib import Path
import re


def family(row):
    phase = row["phase"]
    if phase not in ("call", "definition", "import"):
        return row["error"].split(" for ")[0].split(" at ")[0]
    signature = row["shape"]
    args, _, ret = signature.partition(" -> ")
    method = row["callee"] or row["item"]
    if method.endswith(("::branch", "::from_residual")):
        return "Try and FromResidual"
    types = row["inputs"] + " " + row["result"]
    for pattern, name in (
        (r"\b(Result|Option|ControlFlow)<", "Other enum payloads"),
        (r"\b(Vec|RawVec|VecDeque|Box|Arc|Rc|Weak)<", "Collection and owner descriptors"),
        (r"\b(NonNull|Unique)<|\*(const|mut) ", "Raw and non-null pointers"),
        (r"\b(Iter|IterMut|IntoIter|Map|Filter|Enumerate|Peekable)<", "Iterator state"),
        (r"\[|&str\b", "Slices and arrays"),
        (r"\b(ManuallyDrop|MaybeUninit|UnsafeCell)<", "Storage wrappers"),
        (r"\b(NodeRef|Handle|LeafNode|InternalNode)<", "B-tree nodes and handles"),
        (r"closure@", "Closure environments"),
    ):
        if re.search(pattern, types):
            return name
    if "Indirect(" in ret:
        return "Other indirect results"
    if "Indirect(" in args:
        return "Other indirect inputs"
    if "Pair(" in signature:
        return "Other scalar pairs"
    return "Other direct or ignored lanes"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    counts = Counter()
    for path in parser.parse_args().files:
        with path.open(newline="") as source:
            for row in csv.DictReader(source):
                if row["status"] == "failed":
                    counts[row["phase"], family(row)] += 1
    print("count\tphase\tfirst blocker")
    for (phase, name), count in counts.most_common():
        print(count, phase, name, sep="\t")


if __name__ == "__main__":
    main()
