// Medidor de consumo para Claude Code.
// Claude Code ejecuta este programa como "statusLine" y le pasa por stdin un JSON con
// rate_limits (uso de 5 h y semanal), session_id y cwd. El medidor:
//   1) guarda una copia del consumo para la cuenta de esta carpeta de configuración, y
//   2) reenvía el mismo stdin al statusLine original (p. ej. el de Orca) y devuelve su salida,
// de modo que no se pierde nada de lo que ya funcionaba.
using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.Json.Nodes;
using ClaudeBandeja.Shared;

var input = ReadAllStdin();
var configDir = AppPaths.NormalizeConfigDir(Environment.GetEnvironmentVariable("CLAUDE_CONFIG_DIR"));

try { Record(input, configDir); }
catch (Exception ex) { TryLog("record: " + ex.Message); }

try { return Passthrough(input, configDir); }
catch (Exception ex) { TryLog("passthrough: " + ex.Message); return 0; }

static byte[] ReadAllStdin()
{
    using var stdin = Console.OpenStandardInput();
    using var ms = new MemoryStream();
    stdin.CopyTo(ms);
    return ms.ToArray();
}

static void Record(byte[] input, string configDir)
{
    if (input.Length == 0) return;
    if (JsonNode.Parse(input) is not JsonObject root) return;

    var nowMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
    var sessionId = Str(root["session_id"]);
    var cwd = Str(root["cwd"]) ?? Str(root["workspace"]?["current_dir"]);
    var model = Str(root["model"]?["display_name"]) ?? Str(root["model"]?["id"]);

    if (root["rate_limits"] is not JsonObject rl) return;
    var usage = new JsonObject
    {
        ["configDir"] = configDir,
        ["updatedAt"] = nowMs,
        ["sessionId"] = sessionId,
        ["cwd"] = cwd,
        ["model"] = model,
        ["fiveHour"] = Window(rl["five_hour"]),
        ["sevenDay"] = Window(rl["seven_day"]),
        ["raw"] = rl.DeepClone(),
    };
    AppPaths.WriteAtomic(AppPaths.UsageFileFor(configDir), usage.ToJsonString());
}

static JsonObject? Window(JsonNode? w)
{
    if (w is not JsonObject o) return null;
    double? pct = Num(o["used_percentage"]) ?? Num(o["utilization"]) ?? Num(o["percent_used"]);
    long? resets = null;
    var r = o["resets_at"] ?? o["reset_at"] ?? o["resetsAt"];
    if (r is JsonValue v)
    {
        if (v.TryGetValue<double>(out var d)) resets = (long)(d > 1e12 ? d / 1000 : d);
        else if (v.TryGetValue<long>(out var l)) resets = l > 1_000_000_000_000 ? l / 1000 : l;
        else if (v.TryGetValue<string>(out var s))
        {
            if (double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var ds))
                resets = (long)(ds > 1e12 ? ds / 1000 : ds);
            else if (DateTimeOffset.TryParse(s, CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal, out var dto))
                resets = dto.ToUnixTimeSeconds();
        }
    }
    return new JsonObject { ["pct"] = pct, ["resetsAt"] = resets };
}

static double? Num(JsonNode? n)
{
    if (n is not JsonValue v) return null;
    if (v.TryGetValue<double>(out var d)) return d;
    if (v.TryGetValue<long>(out var l)) return l;
    if (v.TryGetValue<string>(out var s) &&
        double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var ds)) return ds;
    return null;
}

static string? Str(JsonNode? n) =>
    n is JsonValue v && v.TryGetValue<string>(out var s) && !string.IsNullOrWhiteSpace(s) ? s : null;

static int Passthrough(byte[] input, string configDir)
{
    var original = OriginalCommandFor(configDir);
    if (string.IsNullOrWhiteSpace(original)) return 0;

    var psi = new ProcessStartInfo("cmd.exe", "/d /s /c \"" + original + "\"")
    {
        UseShellExecute = false,
        RedirectStandardInput = true,
        RedirectStandardOutput = true,
        CreateNoWindow = true,
    };
    using var p = Process.Start(psi)!;
    var stdout = Console.OpenStandardOutput();
    var outTask = p.StandardOutput.BaseStream.CopyToAsync(stdout);
    using (var stdin = p.StandardInput.BaseStream)
    {
        stdin.Write(input);
    }
    if (!p.WaitForExit(8000))
    {
        try { p.Kill(true); } catch { }
        return 0;
    }
    outTask.Wait(2000);
    stdout.Flush();
    return p.ExitCode;
}

static string? OriginalCommandFor(string configDir)
{
    try
    {
        if (!File.Exists(AppPaths.TapConfigFile)) return null;
        var cfg = JsonNode.Parse(File.ReadAllText(AppPaths.TapConfigFile)) as JsonObject;
        return Str(cfg?["originals"]?[configDir]);
    }
    catch { return null; }
}

static void TryLog(string msg)
{
    try
    {
        Directory.CreateDirectory(AppPaths.Root);
        File.AppendAllText(AppPaths.LogFile,
            $"{DateTime.Now:yyyy-MM-dd HH:mm:ss} [medidor] {msg}{Environment.NewLine}", Encoding.UTF8);
    }
    catch { }
}
