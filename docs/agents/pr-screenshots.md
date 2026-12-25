# Screenshots in a PR

`gh` can't upload images, so a PR's screenshots go on a branch that never merges, `pr-assets/<area>-<topic>`, committed without touching the working tree, and the body links them by raw URL:

```sh
export GIT_INDEX_FILE="$PWD/target/pr-assets.index"; rm -f "$GIT_INDEX_FILE"
git update-index --add --cacheinfo 100644,"$(git hash-object -w <png>)",<topic>/<name>.png   # per image
c=$(git commit-tree "$(git write-tree)" -m "Screenshots for <branch>"); unset GIT_INDEX_FILE
git push origin "$c:refs/heads/pr-assets/<area>-<topic>"
```

Link as `https://raw.githubusercontent.com/Reuzehagel/draft-v2/pr-assets/<area>-<topic>/<topic>/<name>.png`. The repo is public: take settings screenshots from `--settings-preview`, which draws sample data, never the user's own window.
