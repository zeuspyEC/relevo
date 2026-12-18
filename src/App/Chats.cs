using System.Collections.Concurrent;
using System.Text;
using System.Text.Json;

namespace Relevo;

/// <summary>Una conversación de Claude Code guardada en disco.</summary>
internal sealed record ChatInfo(
    string SessionId,
    string? Cwd,
    string Title,
    string? OwnerOrg,
    DateTimeOffset LastActivity)
{
    public string Folder => string.IsNullOrEmpty(Cwd) ? "(sin carpeta)" : Path.GetFileName(Cwd.TrimEnd('\\', '/')) is { Length: > 0 } f ? f : Cwd;
    /// <summary>Con actividad en los últimos 2 minutos: probablemente abierta en otra ventana.</summary>
    public bool ActiveNow => DateTimeOffset.Now - LastActivity < TimeSpan.FromMinutes(2);
}

/// <summary>
/// Lee las conversaciones de ~/.claude/projects (carpeta compartida por ambas cuentas a través de Orca).
/// Solo lee el principio de cada archivo: dueño (session-owner), carpeta y primer mensaje como título.
/// </summary>
internal static class ChatCatalog
{
    private static readonly ConcurrentDictionary<string, (DateTime Stamp, ChatInfo Info)> Cache = new();

    public static string ProjectsDir =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".claude", "projects");

    public static List<ChatInfo> Recent(int max = 40)
    {
        if (Demo.On) return Demo.Chats().Take(max).ToList();
        var result = new List<ChatInfo>();
        if (!Directory.Exists(ProjectsDir)) return result;
        try
        {
            var files = new DirectoryInfo(ProjectsDir)
                .EnumerateDirectories()
                .Where(d => !d.Name.Contains("claude-mem-observer", StringComparison.OrdinalIgnoreCase))
                .SelectMany(d => SafeFiles(d))
                .OrderByDescending(f => f.LastWriteTimeUtc)
                .Take(max * 2);

            foreach (var f in files)
            {
                var info = Get(f);
                if (info is not null) result.Add(info);
                if (result.Count >= max) break;
            }
        }
        catch (Exception ex) { Log.Write("chats: " + ex.Message); }
        return result;
    }

    public static ChatInfo? Find(string sessionId) =>
        Recent(200).FirstOrDefault(c => c.SessionId.Equals(sessionId, StringComparison.OrdinalIgnoreCase));

    private static IEnumerable<FileInfo> SafeFiles(DirectoryInfo d)
    {
        try { return d.EnumerateFiles("*.jsonl", SearchOption.TopDirectoryOnly).ToList(); }
        catch { return Array.Empty<FileInfo>(); }
    }

    private static ChatInfo? Get(FileInfo f)
    {
        var stamp = f.LastWriteTimeUtc;
        if (Cache.TryGetValue(f.FullName, out var c) && c.Stamp == stamp) return c.Info;
        var info = Parse(f);
        if (info is not null) Cache[f.FullName] = (stamp, info);
        return info;
    }

    private static ChatInfo? Parse(FileInfo f)
    {
        string sessionId = Path.GetFileNameWithoutExtension(f.Name);
        string? cwd = null, owner = null, title = null, customTitle = null, entrypoint = null;
        bool sidechain = false;
        try
        {
            using var fs = new FileStream(f.FullName, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var sr = new StreamReader(fs, Encoding.UTF8);
            for (int i = 0; i < 400; i++)
            {
                var line = sr.ReadLine();
                if (line is null) break;
                if (line.Length > 400_000) continue;
                using var doc = JsonDocument.Parse(line);
                var o = doc.RootElement;
                var type = Str(o, "type");
                if (type == "session-owner") owner ??= Str(o, "organizationUuid");
                if (type is "custom-title" or "summary") customTitle ??= Str(o, "customTitle") ?? Str(o, "summary");
                cwd ??= Str(o, "cwd");
                entrypoint ??= Str(o, "entrypoint");
                if (o.TryGetProperty("isSidechain", out var sc) && sc.ValueKind == JsonValueKind.True) sidechain = true;

                if (title is null && type == "user" && !IsTrue(o, "isMeta") && !IsTrue(o, "isCompactSummary")
                    && o.TryGetProperty("message", out var msg) && msg.TryGetProperty("content", out var content))
                {
                    var text = content.ValueKind == JsonValueKind.String ? content.GetString()
                        : content.ValueKind == JsonValueKind.Array
                            ? content.EnumerateArray().Where(p => Str(p, "type") == "text").Select(p => Str(p, "text")).FirstOrDefault()
                            : null;
                    text = Clean(text);
                    if (!string.IsNullOrEmpty(text)) title = text;
                }
                if (owner is not null && cwd is not null && title is not null && entrypoint is not null) break;
            }
        }
        catch (Exception ex) when (ex is IOException or JsonException) { }
        catch (Exception ex) { Log.Write($"chat {f.Name}: {ex.Message}"); }

        if (sidechain && title is null) return null;
        // Solo conversaciones interactivas: fuera las de scripts/SDK (sdk-cli, sdk-ts…) y los bots de Orca.
        if (entrypoint is not null && (entrypoint.StartsWith("sdk", StringComparison.OrdinalIgnoreCase) || entrypoint == "orca")) return null;
        if (title is null && customTitle is null) return null; // sesiones vacías o solo de sistema
        return new ChatInfo(sessionId, cwd, Trim(customTitle ?? title!, 90), owner,
            new DateTimeOffset(f.LastWriteTimeUtc, TimeSpan.Zero).ToLocalTime());
    }

    private static string? Clean(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        text = text.Trim();
        // Mensajes internos (comandos, recordatorios, salidas locales) no sirven como título.
        if (text.StartsWith('<') || text.StartsWith("Caveat:", StringComparison.Ordinal) ||
            text.StartsWith("This session is being continued", StringComparison.Ordinal) ||
            text.StartsWith("[Request interrupted", StringComparison.Ordinal)) return null;
        text = string.Join(' ', text.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        // Mensajes sin contenido («.», «ok», «/login», «continua») no describen la conversación: se busca el siguiente.
        if (text.Count(char.IsLetterOrDigit) < 4 || System.Text.RegularExpressions.Regex.IsMatch(text, @"^/\S+$")) return null;
        return text;
    }

    private static bool IsTrue(JsonElement o, string name) =>
        o.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;

    private static string Trim(string s, int max) => s.Length <= max ? s : s[..(max - 1)] + "…";

    private static string? Str(JsonElement o, string name) =>
        o.ValueKind == JsonValueKind.Object && o.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;
}
