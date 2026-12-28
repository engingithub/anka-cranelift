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


def result_key(row):
    """Do not merge similarly named types from unrelated crate profiles."""
    if row["role"] != "result" or row["phase"] not in ("definition", "call"):
        return None
    # The first arrow separates the lowered argument and result descriptions.
    _, sep, layout = row["shape"].partition(" -> ")
    return row["profile"], row["result"], layout if sep else row["shape"]


def return_mode(row):
    key = result_key(row)
    if key is None:
        return None
    # Unlike type families, this groups unrelated crates that share the
    # same rustc pass mode. Shape parameters follow the mode in parentheses.
    mode = key[2].split("/", 1)[0].split("(", 1)[0]
    return (mode,) if mode in ("Direct", "Pair", "Indirect", "Cast", "Ignore") else ("Other",)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    groups = parser.add_mutually_exclusive_group()
    groups.add_argument("--by-return-mode", action="store_true",
                        help="group rejected results across crates by rustc pass mode")
    groups.add_argument("--by-result", action="store_true",
                        help="rank rejected return types by profile and ABI layout")
    args = parser.parse_args()
    if args.by_return_mode:
        classify, header = return_mode, "count\treturn mode"
    elif args.by_result:
        classify, header = result_key, "count\tprofile\tresult\tlayout"
    else:
        def classify(row):
            return row["phase"], family(row)
        header = "count\tphase\tfirst blocker"
    counts = Counter()
    for path in args.files:
        with path.open(newline="") as source:
            for row in csv.DictReader(source):
                if row["status"] != "failed":
                    continue
                key = classify(row)
                if key is not None:
                    counts[key] += 1
    print(header)
    for key, count in counts.most_common():
        print(count, *key, sep="\t")


if __name__ == "__main__":
    main()
