using System.Diagnostics;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using Relevo.Shared;
using Microsoft.Win32;

namespace Relevo;

internal static class Log
{
    public static void Write(string msg)
    {
        try
        {
            Directory.CreateDirectory(AppPaths.Root);
            File.AppendAllText(AppPaths.LogFile,
                $"{DateTime.Now:yyyy-MM-dd HH:mm:ss} [bandeja] {msg}{Environment.NewLine}", Encoding.UTF8);
        }
        catch { }
    }
}

/// <summary>
/// Modo demo (--demo): oculta datos privados para capturas de pantalla públicas.
/// Correos, títulos de conversaciones, nombre del equipo e IP se sustituyen por ejemplos.
/// </summary>
internal static class Demo
{
    public static bool On { get; set; }
    public static volatile string?[] Orgs = Array.Empty<string?>();

    public static List<ChatInfo> Chats()
    {
        string? Org(int i) => Orgs.Length == 0 ? null : Orgs[i % Orgs.Length];
        var now = DateTimeOffset.Now;
        return new List<ChatInfo>
        {
            new("00000000-demo-0001", @"C:\proyectos\tienda-web", "Agrega el carrito de compras con pago en Stripe", Org(1), now.AddSeconds(-40)),
            new("00000000-demo-0002", @"C:\proyectos\api-reservas", "Revisa por qué fallan los tests de reservas", Org(0), now.AddMinutes(-18)),
            new("00000000-demo-0003", @"C:\proyectos\app-movil", "Migra la pantalla de perfil a Jetpack Compose", Org(1), now.AddHours(-3)),
            new("00000000-demo-0004", @"C:\proyectos\tesis", "Redacta el capítulo de resultados con las gráficas", Org(0), now.AddHours(-26)),
            new("00000000-demo-0005", @"C:\proyectos\scripts", "Automatiza el respaldo diario a la nube", Org(0), now.AddDays(-2)),
        };
    }
}

// ───────────────────────── Preferencias ─────────────────────────

internal sealed class AppSettings
{
    public bool Enabled { get; set; } = true;
    public int AlertPercent { get; set; } = 85;
    public bool RemoteEnabled { get; set; }
    public int RemotePort { get; set; } = 8787;
    public string? RemoteToken { get; set; }
    public List<string> Notified { get; set; } = new();

    public static AppSettings Load()
    {
        try
        {
            if (File.Exists(AppPaths.SettingsFile))
                return JsonSerializer.Deserialize<AppSettings>(File.ReadAllText(AppPaths.SettingsFile)) ?? new();
        }
        catch (Exception ex) { Log.Write("settings: " + ex.Message); }
        return new();
    }

    public void Save()
    {
        if (Notified.Count > 60) Notified.RemoveRange(0, Notified.Count - 60);
        AppPaths.WriteAtomic(AppPaths.SettingsFile,
            JsonSerializer.Serialize(this, new JsonSerializerOptions { WriteIndented = true }));
    }
}

// ───────────────────────── Cuentas (vía CLI de Orca) ─────────────────────────

internal sealed record ClaudeAccount(string Id, string Email, string ConfigDir, bool IsSystem, string? OrgUuid = null)
{
    public string NormalizedDir => AppPaths.NormalizeConfigDir(ConfigDir);
    public string Label => Demo.On ? (IsSystem ? "personal@ejemplo.com" : "trabajo@ejemplo.com") : Email;
}

internal sealed class AccountsSnapshot
{
    public List<ClaudeAccount> Accounts { get; } = new();
    public string ActiveId { get; set; } = "system";
    public string? Error { get; set; }
    public ClaudeAccount? Active => Accounts.FirstOrDefault(a => a.Id == ActiveId);
}

internal static class Orca
{
    public static string ExePath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "Programs", "orca", "resources", "bin", "orca.exe");

    public static bool Installed => File.Exists(ExePath);

    // El CLI de Orca a veces devuelve vacío si se lanzan dos consultas a la vez: van de una en una.
    private static readonly SemaphoreSlim Gate = new(1, 1);

    /// <summary>
    /// Ejecuta el CLI de Orca. Su salida a veces llega vacía (Orca ocupado, actualizándose o arrancando):
    /// se reintenta con espera creciente antes de darlo por fallido.
    /// </summary>
    private static async Task<(int Code, string Out, string Err)> RunAsync(params string[] args)
    {
        await Gate.WaitAsync();
        try
        {
            (int Code, string Out, string Err) r = (-1, "", "");
            for (var attempt = 1; attempt <= 4; attempt++)
            {
                r = await RunCoreAsync(args);
                if (!string.IsNullOrWhiteSpace(r.Out)) return r;
                Log.Write($"orca {args[0]} {args[1]}: salida vacía (intento {attempt}, código {r.Code}{(string.IsNullOrWhiteSpace(r.Err) ? "" : ", " + r.Err.Trim())})");
                await Task.Delay(attempt * 1500);
            }
            return r;
        }
        finally { Gate.Release(); }
    }

    private static async Task<(int Code, string Out, string Err)> RunCoreAsync(string[] args)
    {
        var psi = new ProcessStartInfo(ExePath)
        {
            UseShellExecute = false,
            // Entrada propia: Relevo no tiene consola (y tras leer la de Claude su entrada heredada queda
            // inválida); sin esto el CLI de Orca falla con «Controlador no válido (os error 6)».
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            CreateNoWindow = true,
            StandardOutputEncoding = Encoding.UTF8,
            StandardErrorEncoding = Encoding.UTF8,
        };
        foreach (var a in args) psi.ArgumentList.Add(a);
        using var p = Process.Start(psi)!;
        p.StandardInput.Close();
        var outT = p.StandardOutput.ReadToEndAsync();
        var errT = p.StandardError.ReadToEndAsync();
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        try { await p.WaitForExitAsync(cts.Token); }
        catch (OperationCanceledException) { try { p.Kill(true); } catch { } return (-1, "", "Orca no respondió a tiempo"); }
        return (p.ExitCode, await outT, await errT);
    }

    public static async Task<AccountsSnapshot> ListAsync()
    {
        var snap = new AccountsSnapshot();
        if (!Installed) { snap.Error = "No se encontró Orca en este equipo."; return snap; }
        try
        {
            var (code, stdout, stderr) = await RunAsync("account", "list", "--agent", "claude", "--json");
            if (string.IsNullOrWhiteSpace(stdout))
            {
                snap.Error = "Orca no respondió (¿se está actualizando o reiniciando?).";
                return snap;
            }
            var root = JsonNode.Parse(stdout) as JsonObject;
            if (code != 0 || root?["ok"]?.GetValue<bool>() != true)
            {
                snap.Error = "Orca no devolvió las cuentas" + (string.IsNullOrWhiteSpace(stderr) ? "." : ": " + stderr.Trim());
                return snap;
            }
            var r = root["result"]!;
            var sysEmail = r["systemDefaultEmail"]?.GetValue<string>();
            var sysHome = r["systemDefaultHome"]?.GetValue<string>() ?? AppPaths.SystemDefaultConfigDir;
            if (!string.IsNullOrWhiteSpace(sysEmail))
                snap.Accounts.Add(new ClaudeAccount("system", sysEmail, sysHome, true,
                    r["systemDefaultOrganizationUuid"]?.GetValue<string>()));

            foreach (var a in r["accounts"]?.AsArray() ?? new JsonArray())
            {
                if (a is null) continue;
                if ((a["managedAuthRuntime"]?.GetValue<string>() ?? "host") != "host") continue;
                var id = a["id"]?.GetValue<string>();
                var home = a["home"]?.GetValue<string>();
                if (id is null || home is null) continue;
                snap.Accounts.Add(new ClaudeAccount(id, a["email"]?.GetValue<string>() ?? id, home, false,
                    a["organizationUuid"]?.GetValue<string>()));
            }
            var active = r["activeAccountIdsByRuntime"]?["host"] as JsonValue;
            snap.ActiveId = (active is not null && active.TryGetValue<string>(out var s) ? s : null)
                            ?? (r["activeAccountId"] is JsonValue v && v.TryGetValue<string>(out var s2) ? s2 : null)
                            ?? "system";
        }
        catch (Exception ex)
        {
            snap.Error = "No pude leer las cuentas de Orca: " + ex.Message;
            Log.Write("orca list: " + ex);
        }
        return snap;
    }

    /// <summary>Selecciona la cuenta que usarán los agentes que se abran desde ahora en Orca.</summary>
    public static async Task<string?> SelectAsync(string accountId)
    {
        try
        {
            var (code, stdout, stderr) = await RunAsync("account", "select", "--agent", "claude", "--account", accountId, "--json");
            if (string.IsNullOrWhiteSpace(stdout))
            {
                // Sin respuesta: puede que el cambio se haya aplicado igual. Se comprueba leyendo la lista.
                var check = await ListAsync();
                if (check.Error is null && check.ActiveId == accountId) return null;
                return "Orca no respondió. Ábrelo en la PC o inténtalo en unos segundos.";
            }
            var ok = JsonNode.Parse(stdout)?["ok"]?.GetValue<bool>() == true;
            if (code == 0 && ok) return null;
            Log.Write($"orca select {accountId}: code={code} out={stdout} err={stderr}");
            return string.IsNullOrWhiteSpace(stderr) ? "Orca rechazó el cambio de cuenta." : stderr.Trim();
        }
        catch (Exception ex) { Log.Write("orca select: " + ex); return ex.Message; }
    }
}

// ───────────────────────── Consumo guardado por el medidor ─────────────────────────

internal sealed record UsageWindow(double? Percent, DateTimeOffset? ResetsAt)
{
    public bool HasReset => ResetsAt is { } r && r <= DateTimeOffset.Now;
    /// <summary>Porcentaje vigente: si la ventana ya se reinició, el uso guardado ya no aplica.</summary>
    public double? Effective => HasReset ? 0 : Percent;
}

internal sealed record UsageInfo(UsageWindow? FiveHour, UsageWindow? SevenDay, DateTimeOffset UpdatedAt)
{
    public static UsageInfo? Load(string normalizedDir)
    {
        var path = AppPaths.UsageFileFor(normalizedDir);
        try
        {
            if (!File.Exists(path)) return null;
            var o = JsonNode.Parse(File.ReadAllText(path)) as JsonObject;
            if (o is null) return null;
            return new UsageInfo(Win(o["fiveHour"]), Win(o["sevenDay"]),
                DateTimeOffset.FromUnixTimeMilliseconds(o["updatedAt"]?.GetValue<long>() ?? 0).ToLocalTime());
        }
        catch (Exception ex) { Log.Write("usage read: " + ex.Message); return null; }
    }

    private static UsageWindow? Win(JsonNode? n)
    {
        if (n is not JsonObject o) return null;
        double? pct = o["pct"] is JsonValue pv && pv.TryGetValue<double>(out var d) ? d : null;
        DateTimeOffset? reset = o["resetsAt"] is JsonValue rv && rv.TryGetValue<long>(out var s)
            ? DateTimeOffset.FromUnixTimeSeconds(s).ToLocalTime() : null;
        return new UsageWindow(pct, reset);
    }
}

// ───────────────────────── Conexión del medidor al statusLine ─────────────────────────

internal enum MeterState { Connected, NotConnected }

internal static class Meter
{
    private static readonly JsonSerializerOptions Pretty = new()
    {
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    public static string ExePath => Path.Combine(AppContext.BaseDirectory, "Relevo.Medidor.exe");

    public static string Command
    {
        get
        {
            var p = ExePath.Replace('\\', '/');
            return p.Contains(' ') ? "\"" + p + "\"" : p;
        }
    }

    private static string SettingsPath(string configDir) => Path.Combine(configDir, "settings.json");

    private static JsonObject ReadJson(string path) =>
        File.Exists(path) ? (JsonNode.Parse(File.ReadAllText(path)) as JsonObject ?? new JsonObject()) : new JsonObject();

    private static string? CurrentCommand(JsonObject settings) =>
        settings["statusLine"]?["command"] is JsonValue v && v.TryGetValue<string>(out var s) ? s : null;

    private static bool IsOurs(string? cmd) =>
        cmd is not null && (cmd.Contains("Relevo.Medidor.exe", StringComparison.OrdinalIgnoreCase) ||
                            cmd.Contains("ClaudeBandeja.Medidor.exe", StringComparison.OrdinalIgnoreCase)); // nombre anterior

    /// <summary>Si el statusLine apunta a una versión anterior del medidor, lo actualiza.</summary>
    public static bool UpgradeIfStale(string configDir)
    {
        try
        {
            var current = CurrentCommand(ReadJson(SettingsPath(configDir)));
            if (!IsOurs(current) || current == Command || !File.Exists(ExePath)) return false;
            Connect(configDir);
            Log.Write("medidor actualizado en " + configDir);
            return true;
        }
        catch (Exception ex) { Log.Write("upgrade medidor: " + ex.Message); return false; }
    }

    public static MeterState StateFor(string configDir)
    {
        try { return IsOurs(CurrentCommand(ReadJson(SettingsPath(configDir)))) ? MeterState.Connected : MeterState.NotConnected; }
        catch { return MeterState.NotConnected; }
    }

    /// <summary>
    /// Pone el medidor como statusLine de esa cuenta y guarda el comando anterior para reenviarle todo.
    /// Antes de tocar nada, guarda una copia de settings.json.
    /// </summary>
    public static void Connect(string configDir)
    {
        if (!File.Exists(ExePath)) throw new FileNotFoundException("Falta Relevo.Medidor.exe junto a la app.", ExePath);
        var path = SettingsPath(configDir);
        var settings = ReadJson(path);
        var current = CurrentCommand(settings);

        if (IsOurs(current))
        {
            if (current == Command) return;
        }
        else
        {
            SetOriginal(AppPaths.NormalizeConfigDir(configDir), current);
        }

        if (File.Exists(path))
            File.Copy(path, path + ".bak-claudebandeja-" + DateTime.Now.ToString("yyyyMMdd-HHmmss"), overwrite: false);

        var sl = settings["statusLine"] as JsonObject ?? new JsonObject { ["type"] = "command" };
        sl["command"] = Command;
        settings["statusLine"] = sl;
        AppPaths.WriteAtomic(path, settings.ToJsonString(Pretty));
        Log.Write($"medidor conectado en {configDir} (anterior: {current ?? "ninguno"})");
    }

    /// <summary>Devuelve el statusLine original de esa cuenta.</summary>
    public static void Disconnect(string configDir)
    {
        var path = SettingsPath(configDir);
        if (!File.Exists(path)) return;
        var settings = ReadJson(path);
        if (!IsOurs(CurrentCommand(settings))) return;

        var original = GetOriginal(AppPaths.NormalizeConfigDir(configDir));
        File.Copy(path, path + ".bak-claudebandeja-" + DateTime.Now.ToString("yyyyMMdd-HHmmss"), overwrite: false);
        if (original is null) settings.Remove("statusLine");
        else if (settings["statusLine"] is JsonObject sl) sl["command"] = original;
        AppPaths.WriteAtomic(path, settings.ToJsonString(Pretty));
        Log.Write($"medidor desconectado en {configDir} (restaurado: {original ?? "ninguno"})");
    }

    private static JsonObject ReadTapConfig() =>
        File.Exists(AppPaths.TapConfigFile)
            ? JsonNode.Parse(File.ReadAllText(AppPaths.TapConfigFile)) as JsonObject ?? new JsonObject()
            : new JsonObject();

    private static void SetOriginal(string normalizedDir, string? command)
    {
        var cfg = ReadTapConfig();
        var originals = cfg["originals"] as JsonObject ?? new JsonObject();
        if (command is null) originals.Remove(normalizedDir); else originals[normalizedDir] = command;
        cfg["originals"] = originals;
        AppPaths.WriteAtomic(AppPaths.TapConfigFile, cfg.ToJsonString(Pretty));
    }

    private static string? GetOriginal(string normalizedDir) =>
        ReadTapConfig()["originals"]?[normalizedDir] is JsonValue v && v.TryGetValue<string>(out var s) ? s : null;
}

// ───────────────────────── Inicio con Windows ─────────────────────────

internal static class Migration
{
    /// <summary>Trae datos e inicio con Windows de la versión anterior («ClaudeBandeja»).</summary>
    public static void Run()
    {
        try
        {
            var legacy = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ClaudeBandeja");
            if (Directory.Exists(legacy) && !Directory.Exists(AppPaths.Root))
            {
                Directory.Move(legacy, AppPaths.Root);
                Log.Write("datos migrados desde ClaudeBandeja");
            }
        }
        catch (Exception ex) { Log.Write("migración de datos: " + ex.Message); }
        try { Autostart.Migrate(); } catch (Exception ex) { Log.Write("migración de inicio: " + ex.Message); }
    }
}

/// <summary>
/// Vigía: tarea programada de Windows que cada 5 minutos abre Relevo con --quiet. Si ya está abierta no hace
/// nada; si se cerró (corte, cierre inesperado), la vuelve a abrir. Así el celular no se queda sin PC.
/// Va de la mano con «Iniciar con Windows».
/// </summary>
internal static class Watchdog
{
    private const string TaskName = "Relevo (vigia)";

    public static void Sync()
    {
        try { if (Autostart.Enabled) Install(); else Remove(); }
        catch (Exception ex) { Log.Write("vigía: " + ex.Message); }
    }

    public static void Install()
    {
        var tr = $"\"{Application.ExecutablePath}\" --quiet";
        var code = Run("/Create", "/F", "/SC", "MINUTE", "/MO", "5", "/IT", "/TN", TaskName, "/TR", tr);
        if (code != 0) Log.Write($"vigía: schtasks devolvió {code}");
    }

    public static void Remove() => Run("/Delete", "/F", "/TN", TaskName);

    private static int Run(params string[] args)
    {
        var psi = new System.Diagnostics.ProcessStartInfo("schtasks.exe") { CreateNoWindow = true, UseShellExecute = false, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true };
        foreach (var a in args) psi.ArgumentList.Add(a);
        using var p = System.Diagnostics.Process.Start(psi)!;
        p.StandardOutput.ReadToEnd(); p.StandardError.ReadToEnd();
        p.WaitForExit(15000);
        return p.ExitCode;
    }
}

internal static class Autostart
{
    private const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string Name = "Relevo";
    private const string LegacyName = "ClaudeBandeja";

    /// <summary>Si había una entrada del nombre anterior, la cambia por la del exe actual.</summary>
    public static void Migrate()
    {
        using var k = Registry.CurrentUser.OpenSubKey(RunKey, writable: true);
        if (k?.GetValue(LegacyName) is null) return;
        k.DeleteValue(LegacyName, throwOnMissingValue: false);
        k.SetValue(Name, "\"" + Application.ExecutablePath + "\"");
        Log.Write("inicio con Windows migrado a Relevo");
    }

    public static bool Enabled
    {
        get
        {
            using var k = Registry.CurrentUser.OpenSubKey(RunKey);
            return k?.GetValue(Name) is string s && s.Contains(Application.ExecutablePath, StringComparison.OrdinalIgnoreCase);
        }
        set
        {
            using var k = Registry.CurrentUser.CreateSubKey(RunKey);
            if (value) k.SetValue(Name, "\"" + Application.ExecutablePath + "\"");
            else k.DeleteValue(Name, throwOnMissingValue: false);
            Watchdog.Sync();
        }
    }
}
