I reviewed the sample project and followed the report from the command line to the preview window. The command reads the saved settings, builds a report in memory, and passes it to the display layer. The export command shares that report. A change to the saved settings would affect both paths.

The current display shows every section. Some of the longer reports include details that are useful during troubleshooting but make the preview hard to scan. The tests compare the exported text with a saved example. They also verify that a preview can be opened without first saving a file.

I found three places where the behavior could be adjusted. The report builder controls which sections exist. The preview controls which sections are expanded. The settings file can provide a default across sessions. Each choice has different implications for existing reports.

Before I write the plan, I would like to settle the scope of the change.

### Question 1 of 5: Preview defaults

**Which sections should the preview expand by default?**

1. **All sections** — Keep the current behavior.
2. **Summary only** — Leave details available on demand.
3. **Last selection** — Restore the previous view.

**My recommendation:** Option 2 keeps exports stable and makes long reports easier to scan.
