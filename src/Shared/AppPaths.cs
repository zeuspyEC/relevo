using System.Security.Cryptography;
using System.Text;

namespace ClaudeBandeja.Shared;

/// <summary>Rutas compartidas entre la app de bandeja y el medidor (statusline tap).</summary>
public static class AppPaths
{
    public static string Root =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ClaudeBandeja");

    public static string UsageDir => Path.Combine(Root, "usage");
    public static string TapConfigFile => Path.Combine(Root, "tap.json");
    public static string SettingsFile => Path.Combine(Root, "settings.json");
    public static string LogFile => Path.Combine(Root, "bandeja.log");

    /// <summary>Carpeta de configuración que usa Claude Code cuando CLAUDE_CONFIG_DIR no está definida.</summary>
    public static string SystemDefaultConfigDir =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".claude");

    /// <summary>Normaliza una carpeta de configuración para usarla como clave estable.</summary>
    public static string NormalizeConfigDir(string? dir)
    {
        if (string.IsNullOrWhiteSpace(dir)) dir = SystemDefaultConfigDir;
        try { dir = Path.GetFullPath(dir.Replace('/', '\\')); } catch { }
        return dir.TrimEnd('\\', '/').ToLowerInvariant();
    }

    public static string KeyFor(string normalizedConfigDir)
    {
        var hash = SHA1.HashData(Encoding.UTF8.GetBytes(normalizedConfigDir));
        return Convert.ToHexString(hash, 0, 6).ToLowerInvariant();
    }

    public static string UsageFileFor(string normalizedConfigDir) =>
        Path.Combine(UsageDir, KeyFor(normalizedConfigDir) + ".json");

    /// <summary>Escritura atómica: archivo temporal y luego reemplazo.</summary>
    public static void WriteAtomic(string path, string content)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        var tmp = path + "." + Environment.ProcessId + ".tmp";
        File.WriteAllText(tmp, content, new UTF8Encoding(false));
        File.Move(tmp, path, overwrite: true);
    }
}
