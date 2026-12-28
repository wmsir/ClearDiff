package cn.fwpt.cleardiff

import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.actionSystem.ActionUpdateThread
import com.intellij.openapi.actionSystem.AnAction
import com.intellij.openapi.actionSystem.AnActionEvent
import com.intellij.openapi.actionSystem.CommonDataKeys
import com.intellij.openapi.options.ShowSettingsUtil
import com.intellij.openapi.project.DumbAware
import com.intellij.openapi.project.Project
import com.intellij.openapi.vfs.VirtualFile
import java.nio.file.Path

internal object ClearDiffSelectionStore {
    @Volatile
    var markedLeftPath: String? = null
}

internal object ClearDiffLauncher {
    private const val NOTIFICATION_GROUP_ID = "ClearDiff.Notifications"

    fun parseSafeExtraArgs(raw: String): List<String> {
        if (raw.isBlank()) return emptyList()
        return raw.trim()
            .split(Regex("\\s+"))
            .filter { it.isNotEmpty() }
            .onEach { token ->
                require(token.none { it.code < 0x20 || it.code == 0x7F }) {
                    "ClearDiff extra arguments contain illegal control characters."
                }
                require(token != "--") {
                    "Extra arguments must not include '--'; it is appended automatically."
                }
            }
    }

    fun buildCommandLine(
        executablePath: Path,
        targetPaths: List<String>,
        extraArgsRaw: String = ""
    ): GeneralCommandLine {
        require(targetPaths.size in 1..4) {
            "ClearDiff expects between 1 and 4 target paths."
        }
        targetPaths.forEach { target ->
            require(target.isNotBlank() && target.none { it.code < 0x20 || it.code == 0x7F }) {
                "Target path contains illegal control characters."
            }
        }

        val cmd = GeneralCommandLine(executablePath.toString())
        val extraArgs = parseSafeExtraArgs(extraArgsRaw)
        if (extraArgs.isNotEmpty()) {
            cmd.addParameters(extraArgs)
        }
        // Always terminate options with '--' and spawn directly (no shell interpolation).
        cmd.addParameter("--")
        cmd.addParameters(targetPaths)
        return cmd
    }

    fun launch(project: Project?, targetPaths: List<String>) {
        val settings = ClearDiffSettings.getInstance()
        val exePath = settings.resolveExecutablePath()
        if (exePath == null) {
            notify(
                project,
                "ClearDiff executable was not found. Configure its path in Settings -> Tools -> ClearDiff.",
                NotificationType.WARNING
            )
            ShowSettingsUtil.getInstance().showSettingsDialog(project, ClearDiffSettingsConfigurable::class.java)
            return
        }

        try {
            val cmd = buildCommandLine(exePath, targetPaths, settings.extraArgs)
            cmd.createProcess()
        } catch (ex: Exception) {
            notify(
                project,
                "Failed to launch ClearDiff: ${ex.message ?: ex.javaClass.simpleName}",
                NotificationType.ERROR
            )
        }
    }

    fun collectLocalPaths(event: AnActionEvent): List<String> {
        val files: Array<VirtualFile> = event.getData(CommonDataKeys.VIRTUAL_FILE_ARRAY)
            ?: event.getData(CommonDataKeys.VIRTUAL_FILE)?.let { arrayOf(it) }
            ?: emptyArray()
        return files
            .filter { it.isInLocalFileSystem }
            .mapNotNull { runCatching { it.toNioPath().toString() }.getOrNull() ?: it.path }
            .distinct()
    }

    fun notify(project: Project?, content: String, type: NotificationType) {
        NotificationGroupManager.getInstance()
            .getNotificationGroup(NOTIFICATION_GROUP_ID)
            .createNotification("ClearDiff", content, type)
            .notify(project)
    }
}

class CompareWithClearDiffAction : AnAction(), DumbAware {
    override fun getActionUpdateThread(): ActionUpdateThread = ActionUpdateThread.BGT

    override fun update(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        val hasMarkedLeft = !ClearDiffSelectionStore.markedLeftPath.isNullOrBlank()

        when {
            paths.size == 2 -> {
                e.presentation.isEnabledAndVisible = true
                e.presentation.text = "Compare 2 Items with ClearDiff"
            }

            paths.size == 3 -> {
                e.presentation.isEnabledAndVisible = true
                e.presentation.text = "3-Way Merge with ClearDiff"
            }

            paths.size == 1 && hasMarkedLeft && ClearDiffSelectionStore.markedLeftPath != paths[0] -> {
                e.presentation.isEnabledAndVisible = true
                val leftName = Path.of(ClearDiffSelectionStore.markedLeftPath!!).fileName?.toString() ?: "Left"
                e.presentation.text = "Compare with '$leftName' in ClearDiff"
            }

            else -> {
                e.presentation.isEnabledAndVisible = false
            }
        }
    }

    override fun actionPerformed(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        val targets = when {
            paths.size == 2 || paths.size == 3 -> paths
            paths.size == 1 && !ClearDiffSelectionStore.markedLeftPath.isNullOrBlank() -> {
                listOf(ClearDiffSelectionStore.markedLeftPath!!, paths[0])
            }

            else -> {
                ClearDiffLauncher.notify(
                    e.project,
                    "Select 2 files/folders to compare, 3 items for 3-way merge, or mark a left side first.",
                    NotificationType.INFORMATION
                )
                return
            }
        }
        ClearDiffLauncher.launch(e.project, targets)
    }
}

class SelectLeftForClearDiffAction : AnAction(), DumbAware {
    override fun getActionUpdateThread(): ActionUpdateThread = ActionUpdateThread.BGT

    override fun update(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        e.presentation.isEnabledAndVisible = paths.size == 1
    }

    override fun actionPerformed(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        val left = paths.firstOrNull() ?: return
        ClearDiffSelectionStore.markedLeftPath = left
        val name = Path.of(left).fileName?.toString() ?: left
        ClearDiffLauncher.notify(
            e.project,
            "Marked '$name' as the left comparison side. Right-click another file or folder to compare.",
            NotificationType.INFORMATION
        )
    }
}

class CompareWithMarkedLeftAction : AnAction(), DumbAware {
    override fun getActionUpdateThread(): ActionUpdateThread = ActionUpdateThread.BGT

    override fun update(e: AnActionEvent) {
        val left = ClearDiffSelectionStore.markedLeftPath
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        val visible = !left.isNullOrBlank() && paths.size == 1 && paths[0] != left
        e.presentation.isEnabledAndVisible = visible
        if (visible && left != null) {
            val leftName = Path.of(left).fileName?.toString() ?: left
            e.presentation.text = "ClearDiff: Compare with '$leftName'"
        }
    }

    override fun actionPerformed(e: AnActionEvent) {
        val left = ClearDiffSelectionStore.markedLeftPath
        val right = ClearDiffLauncher.collectLocalPaths(e).firstOrNull()
        if (left.isNullOrBlank() || right.isNullOrBlank()) {
            ClearDiffLauncher.notify(
                e.project,
                "Mark a left file or folder using 'ClearDiff: Select Left Side' first.",
                NotificationType.WARNING
            )
            return
        }
        ClearDiffLauncher.launch(e.project, listOf(left, right))
    }
}
