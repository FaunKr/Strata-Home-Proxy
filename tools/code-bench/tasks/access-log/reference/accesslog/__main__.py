"""`python3 -m accesslog`."""

import sys

from .cli import main

sys.exit(main(sys.argv[1:]))
