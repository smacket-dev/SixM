# SixM upgrade and recovery

1. Close the game, VODKA and launcher. Stop the server with `quit`. Keep the old
   installation, server configuration, saves and a copy of your launcher settings
   from `%APPDATA%\SixM` in a private location.
   For a server, copy its whole data folder, including `resources`, `sixm-kvp`, `sixm-server.identity` and
   `sixm-server.key` if there is one.
2. Compare `Get-FileHash .\<archive>.zip -Algorithm SHA256` with the digest on
   the SixM release page. Extract to a new directory. Keep the old folder intact.
3. Review the changelog and known issues. Compare your server configuration with
   the example. Use the new server and launcher together on every participating PC.
   Check that VODKA loads one SixM DLL. Test a local join and leave before inviting others.
4. If the upgrade fails, close everything again. Run the saved launcher from the
   previous folder and reselect VODKA so it deploys the matching DLL. Start the matching
   old server with its saved configuration: an older server refuses settings it doesn't know. Check the loaded version before playing.
   Restore settings from the backup if needed. Keep saves separate from program files.

The launcher offers experimental builds only with **Test builds** selected under **Settings > Updates**.
Launchers up to 3.0.7 refuse newer archives with "unexpected executable" or "missing SHA256SUMS.txt" and change nothing.
Download the Windows ZIP by hand once and extract it into a new folder.
Rolling back between published builds has been tested on one PC only.
