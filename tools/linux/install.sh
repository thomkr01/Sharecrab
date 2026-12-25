#!/bin/sh
# Installs Sharecrab for you alone, into your home folder. No password is needed.
# To remove it again: right-click its icon and choose "Uninstall Sharecrab",
# or run ~/.local/bin/sharecrab --uninstall. It asks first; add --yes to skip that.
cd -- "$(dirname -- "$0")" && exec ./sharecrab --install .
