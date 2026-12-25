# Files of older versions

Each folder holds the files as one version of Sharecrab wrote them: the settings and the history,
and a theme file and a glass file if that version had them. All content is made up. The tests in `src/oldfiles.rs` read these files
with the current code and compare each value.

## When a test fails

A value of an older version is not read as it was. Read the value under its old name. Do not change
the files of a released version. Do not use a stored name again with a different meaning.

If you removed a setting because its function is gone, add its name to `GONE` in `src/oldfiles.rs`.

## Add the files of a new release

1. Run this command with the new version number:

   ```
   SHARECRAB_SAMPLE=0.6.0 cargo test write_a_sample -- --ignored --nocapture
   ```

   On Windows, set the variable first: `$env:SHARECRAB_SAMPLE = "0.6.0"`.
2. The command names each new setting that kept its default value. In the new `settings.json`,
   give that setting a different value.
3. If the release added a new kind of file or a new field in the history, add it to the new folder.
4. Run `cargo test oldfiles`.
5. Add the version to the list in `versions()` and commit the folder.
