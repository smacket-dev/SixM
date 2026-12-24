# SixM website

Static pages for https://smacket-dev.github.io/SixM/. No framework, JavaScript, trackers or outside requests.

```sh
python3 site/build.py                      # writes site/_site
python3 -m http.server -d site/_site       # preview on http://localhost:8000
```

`build.py` fills in the progress figure from the README and the status lists from the feature
comparison, and fails if a link points to a repository file that no longer exists.

[pages.yml](../.github/workflows/pages.yml) publishes the site from `main`. It is skipped while the
repository is private. After the repository becomes public, choose **GitHub Actions** under
**Settings > Pages > Source** once, then run the workflow.

The Windows and Linux links share one published version. Update `VERSION` and `WINDOWS_BYTES` in `build.py` after verifying both release assets. The download panel uses the native HTML popover with a releases link for older browsers.

The sunset illustration in `assets/bay.jpg` was generated for this site. Pictures must follow [the branding rules](../docs/sixm/branding/BRANDING.md): no game screenshots or
key art, and only sample players. The font is Archivo, under the
[SIL Open Font License](assets/fonts/Archivo-OFL.txt).
