package cn.fwpt.cleardiff

import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.notification.NotificationType
import com.intellij.openapi.actionSystem.ActionUpdateThread
import com.intellij.openapi.actionSystem.AnAction
import com.intellij.openapi.actionSystem.AnActionEvent
import com.intellij.openapi.project.DumbAware
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.security.SecureRandom
import java.util.concurrent.TimeUnit

internal data class GitConflictStageFiles(
    val oursPath: Path,
    val theirsPath: Path,
    val basePath: Path,
    val outputPath: Path
)

internal object GitConflictStageExtractor {
    private val random = SecureRandom()
    private val stageLineRegex = Regex("^\\d+\\s+[0-9a-fA-F]{40,64}\\s+([123])\\t")
    private const val GIT_TIMEOUT_SECONDS = 15L

    private fun runGitProcess(args: List<String>): Pair<Int, ByteArray> {
        val cmd = GeneralCommandLine("git")
            .withParameters(args)
            .withEnvironment("GIT_TERMINAL_PROMPT", "0")
        val process = cmd.createProcess()
        val stdout = process.inputStream.readAllBytes()
        val finished = process.waitFor(GIT_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        if (!finished) {
            process.destroyForcibly()
            throw IllegalStateException("Git command timed out while reading conflict stages.")
        }
        return process.exitValue() to stdout
    }

    private fun sanitizeExtension(filePath: Path): String {
        val name = filePath.fileName?.toString() ?: ""
        val dot = name.lastIndexOf('.')
        if (dot <= 0 || dot >= name.length - 1) return ".txt"
        val ext = name.substring(dot)
        return if (Regex("^\\.[A-Za-z0-9_-]{1,16}$").matches(ext)) ext else ".txt"
    }

    private fun writeTempStage(prefix: String, referenceFile: Path, content: ByteArray): Path {
        val tempRoot = Path.of(System.getProperty("java.io.tmpdir"), "cleardiff-jetbrains")
        Files.createDirectories(tempRoot)
        val nonce = ByteArray(8).also { random.nextBytes(it) }.joinToString("") { "%02x".format(it) }
        val ext = sanitizeExtension(referenceFile)
        val tempFile = tempRoot.resolve("${prefix}_${nonce}${ext}")
        Files.write(tempFile, content)
        tempFile.toFile().deleteOnExit()
        return tempFile
    }

    fun extractStages(targetFile: Path): GitConflictStageFiles {
        val resolvedTarget = targetFile.toAbsolutePath().normalize()
        val parentDir = resolvedTarget.parent
            ?: throw IllegalArgumentException("Cannot resolve parent directory for $resolvedTarget")

        val (topCode, topOut) = runGitProcess(
            listOf("-C", parentDir.toString(), "rev-parse", "--show-toplevel")
        )
        if (topCode != 0) {
            throw IllegalStateException("Selected file is not inside a Git repository.")
        }
        val repoRoot = Path.of(String(topOut, StandardCharsets.UTF_8).trim()).toAbsolutePath().normalize()
        if (!resolvedTarget.startsWith(repoRoot)) {
            throw IllegalArgumentException("Target file is outside the Git repository root.")
        }
        val relPosix = repoRoot.relativize(resolvedTarget).toString().replace('\\', '/')

        val (lsCode, lsOut) = runGitProcess(
            listOf("-C", repoRoot.toString(), "ls-files", "-u", "--", relPosix)
        )
        if (lsCode != 0) {
            throw IllegalStateException("Failed to inspect Git unmerged index stages.")
        }
        val stages = String(lsOut, StandardCharsets.UTF_8)
            .lineSequence()
            .mapNotNull { line -> stageLineRegex.find(line)?.groupValues?.get(1)?.toIntOrNull() }
            .toSet()

        if (stages.isEmpty()) {
            throw IllegalStateException("Selected file has no active Git merge conflict stages.")
        }

        fun readStage(stage: Int): ByteArray {
            if (!stages.contains(stage)) return ByteArray(0)
            val (code, bytes) = runGitProcess(
                listOf("-C", repoRoot.toString(), "show", ":$stage:$relPosix")
            )
            if (code != 0) {
                throw IllegalStateException("Failed to read Git index stage :$stage: for $relPosix.")
            }
            return bytes
        }

        val basePath = writeTempStage("git_base", resolvedTarget, readStage(1))
        val oursPath = writeTempStage("git_ours", resolvedTarget, readStage(2))
        val theirsPath = writeTempStage("git_theirs", resolvedTarget, readStage(3))
        return GitConflictStageFiles(
            oursPath = oursPath,
            theirsPath = theirsPath,
            basePath = basePath,
            outputPath = resolvedTarget
        )
    }
}

/**
 * JetBrains IDE action (`ClearDiff.MergeThreeWay`) supporting both:
 * 1. Direct 3-way merge when 3 local files or folders are selected (Left, Right, Base).
 * 2. Automatic Git conflict 3-way merge when 1 conflicted local file is selected, extracting
 *    `:1:` Base, `:2:` Ours, and `:3:` Theirs stages without a shell and writing output back
 *    to the conflicted workspace file.
 */
class MergeThreeWayWithClearDiffAction : AnAction(), DumbAware {
    override fun getActionUpdateThread(): ActionUpdateThread = ActionUpdateThread.BGT

    override fun update(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        when (paths.size) {
            3 -> {
                e.presentation.isEnabledAndVisible = true
                e.presentation.text = "ClearDiff: 3-Way Merge Selected (3 Items)"
            }

            1 -> {
                val single = Path.of(paths[0])
                val isFile = Files.isRegularFile(single)
                e.presentation.isEnabledAndVisible = isFile
                if (isFile) {
                    e.presentation.text = "ClearDiff: 3-Way Merge Git Conflict"
                }
            }

            else -> {
                e.presentation.isEnabledAndVisible = false
            }
        }
    }

    override fun actionPerformed(e: AnActionEvent) {
        val paths = ClearDiffLauncher.collectLocalPaths(e)
        when (paths.size) {
            3 -> ClearDiffLauncher.launch(e.project, paths)
            1 -> {
                try {
                    val stages = GitConflictStageExtractor.extractStages(Path.of(paths[0]))
                    ClearDiffLauncher.launch(
                        e.project,
                        listOf(
                            stages.oursPath.toString(),
                            stages.theirsPath.toString(),
                            stages.basePath.toString(),
                            stages.outputPath.toString()
                        )
                    )
                } catch (ex: Exception) {
                    ClearDiffLauncher.notify(
                        e.project,
                        "Unable to start 3-way Git conflict merge: ${ex.message ?: ex.javaClass.simpleName}",
                        NotificationType.WARNING
                    )
                }
            }

            else -> {
                ClearDiffLauncher.notify(
                    e.project,
                    "Select 3 files/folders for 3-way merge, or 1 Git conflicted file to resolve stages.",
                    NotificationType.INFORMATION
                )
            }
        }
    }
}
