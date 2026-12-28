package cn.fwpt.cleardiff

import com.intellij.openapi.components.PersistentStateComponent
import com.intellij.openapi.components.Service
import com.intellij.openapi.components.State
import com.intellij.openapi.components.Storage
import com.intellij.openapi.components.service
import com.intellij.openapi.fileChooser.FileChooserDescriptorFactory
import com.intellij.openapi.options.Configurable
import com.intellij.openapi.ui.TextFieldWithBrowseButton
import com.intellij.openapi.util.SystemInfo
import com.intellij.ui.components.JBLabel
import com.intellij.ui.components.JBTextField
import com.intellij.util.ui.FormBuilder
import java.io.File
import java.nio.file.Files
import java.nio.file.Path
import javax.swing.JComponent
import javax.swing.JPanel

@Service(Service.Level.APP)
@State(
    name = "cn.fwpt.cleardiff.ClearDiffSettings",
    storages = [Storage("ClearDiffSettings.xml")]
)
class ClearDiffSettings : PersistentStateComponent<ClearDiffSettings.State> {

    data class State(
        var executablePath: String = "",
        var extraArgs: String = ""
    )

    private var currentState = State()

    override fun getState(): State = currentState

    override fun loadState(state: State) {
        currentState = state
    }

    var executablePath: String
        get() = currentState.executablePath
        set(value) {
            currentState.executablePath = value.trim()
        }

    var extraArgs: String
        get() = currentState.extraArgs
        set(value) {
            currentState.extraArgs = value.trim()
        }

    fun resolveExecutablePath(): Path? {
        val configured = currentState.executablePath.trim().trim('"')
        if (configured.isNotEmpty()) {
            val expanded = expandHome(configured)
            val path = Path.of(expanded)
            if (Files.isRegularFile(path)) {
                return path
            }
            if (SystemInfo.isMac && expanded.lowercase().endsWith(".app")) {
                val bundleBinary = path.resolve("Contents").resolve("MacOS").resolve("ClearDiff")
                if (Files.isRegularFile(bundleBinary)) {
                    return bundleBinary
                }
            }
            return null
        }

        for (candidate in standardCandidatePaths()) {
            if (Files.isRegularFile(candidate)) {
                return candidate
            }
        }

        val pathEnv = System.getenv("PATH") ?: ""
        val exeNames = if (SystemInfo.isWindows) {
            listOf("ClearDiff.exe", "cleardiff.exe")
        } else {
            listOf("ClearDiff", "cleardiff")
        }
        for (entry in pathEnv.split(File.pathSeparator)) {
            val dir = entry.trim().trim('"')
            if (dir.isEmpty()) continue
            for (name in exeNames) {
                val candidate = runCatching { Path.of(dir, name) }.getOrNull() ?: continue
                if (Files.isRegularFile(candidate)) {
                    return candidate
                }
            }
        }
        return null
    }

    private fun expandHome(raw: String): String {
        val home = System.getProperty("user.home") ?: return raw
        return when {
            raw == "~" -> home
            raw.startsWith("~/") || raw.startsWith("~\\") -> Path.of(home, raw.substring(2)).toString()
            else -> raw
        }
    }

    private fun standardCandidatePaths(): List<Path> {
        val home = System.getProperty("user.home") ?: ""
        return when {
            SystemInfo.isWindows -> buildList {
                val localAppData = System.getenv("LOCALAPPDATA")
                if (!localAppData.isNullOrBlank()) {
                    add(Path.of(localAppData, "Programs", "ClearDiff", "ClearDiff.exe"))
                    add(Path.of(localAppData, "ClearDiff", "ClearDiff.exe"))
                }
                val programFiles = System.getenv("ProgramFiles") ?: "C:\\Program Files"
                add(Path.of(programFiles, "ClearDiff", "ClearDiff.exe"))
                val programFilesX86 = System.getenv("ProgramFiles(x86)")
                if (!programFilesX86.isNullOrBlank()) {
                    add(Path.of(programFilesX86, "ClearDiff", "ClearDiff.exe"))
                }
            }

            SystemInfo.isMac -> buildList {
                add(Path.of("/Applications/ClearDiff.app/Contents/MacOS/ClearDiff"))
                if (home.isNotBlank()) {
                    add(Path.of(home, "Applications", "ClearDiff.app", "Contents", "MacOS", "ClearDiff"))
                }
                add(Path.of("/usr/local/bin/cleardiff"))
                add(Path.of("/opt/homebrew/bin/cleardiff"))
            }

            else -> buildList {
                add(Path.of("/usr/bin/ClearDiff"))
                add(Path.of("/usr/bin/cleardiff"))
                add(Path.of("/usr/local/bin/ClearDiff"))
                add(Path.of("/usr/local/bin/cleardiff"))
                add(Path.of("/opt/apps/cn.fwpt.cleardiff/files/bin/ClearDiff"))
                if (home.isNotBlank()) {
                    add(Path.of(home, ".local", "bin", "ClearDiff"))
                    add(Path.of(home, ".local", "bin", "cleardiff"))
                }
            }
        }
    }

    companion object {
        fun getInstance(): ClearDiffSettings = service()
    }
}

class ClearDiffSettingsConfigurable : Configurable {
    private var panel: JPanel? = null
    private var exeField: TextFieldWithBrowseButton? = null
    private var extraArgsField: JBTextField? = null
    private var detectedLabel: JBLabel? = null

    override fun getDisplayName(): String = "ClearDiff"

    override fun createComponent(): JComponent {
        val executablePicker = TextFieldWithBrowseButton().apply {
            addBrowseFolderListener(
                "Select ClearDiff Executable",
                "Choose the ClearDiff executable path (leave empty for automatic detection)",
                null,
                FileChooserDescriptorFactory.createSingleFileNoJarsDescriptor()
            )
        }
        val extraArgsInput = JBTextField()
        val statusLabel = JBLabel()

        exeField = executablePicker
        extraArgsField = extraArgsInput
        detectedLabel = statusLabel

        val built = FormBuilder.createFormBuilder()
            .addLabeledComponent(JBLabel("ClearDiff executable path:"), executablePicker, 1, false)
            .addLabeledComponent(JBLabel("Extra arguments (optional):"), extraArgsInput, 1, false)
            .addComponent(statusLabel, 8)
            .addComponentFillVertically(JPanel(), 0)
            .panel

        panel = built
        reset()
        return built
    }

    override fun isModified(): Boolean {
        val settings = ClearDiffSettings.getInstance()
        return (exeField?.text?.trim() ?: "") != settings.executablePath ||
            (extraArgsField?.text?.trim() ?: "") != settings.extraArgs
    }

    override fun apply() {
        val settings = ClearDiffSettings.getInstance()
        settings.executablePath = exeField?.text?.trim() ?: ""
        settings.extraArgs = extraArgsField?.text?.trim() ?: ""
        refreshStatusLabel()
    }

    override fun reset() {
        val settings = ClearDiffSettings.getInstance()
        exeField?.text = settings.executablePath
        extraArgsField?.text = settings.extraArgs
        refreshStatusLabel()
    }

    override fun disposeUIResources() {
        panel = null
        exeField = null
        extraArgsField = null
        detectedLabel = null
    }

    private fun refreshStatusLabel() {
        val resolved = ClearDiffSettings.getInstance().resolveExecutablePath()
        detectedLabel?.text = if (resolved != null) {
            "Detected ClearDiff executable: $resolved"
        } else {
            "ClearDiff was not auto-detected. Install from https://fwpt.cn/cleardiff.html or select the binary above."
        }
    }
}
