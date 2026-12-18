using System.Collections.Concurrent;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Logging;

namespace Relevo;

/// <summary>Lo que el servidor necesita de la app de bandeja. Todo debe ser seguro entre hilos.</summary>
internal interface IRemoteBackend
{
    AccountsSnapshot Snapshot { get; }
    Task<string?> SelectAccountAsync(string accountId);
    void Notify(string message);
}

/// <summary>
/// Servidor HTTP para la app del celular. Escucha solo en la IP de Tailscale (tráfico cifrado entre tus
/// dispositivos) y en localhost. Cada petición a /api exige la clave de emparejamiento.
/// </summary>
internal sealed class RemoteServer : IAsyncDisposable
{
    private readonly IRemoteBackend _backend;
    private readonly string _token;
    private readonly int _port;
    private WebApplication? _app;
    private readonly ConcurrentDictionary<string, (int Count, DateTime Since)> _failures = new();

    public IReadOnlyList<string> Urls { get; private set; } = Array.Empty<string>();
    public string? PairUrl { get; private set; }

    public RemoteServer(IRemoteBackend backend, string token, int port)
    {
        _backend = backend;
        _token = token;
        _port = port;
    }

    public static IPAddress? TailscaleAddress()
    {
        foreach (var ni in NetworkInterface.GetAllNetworkInterfaces())
        {
            if (ni.OperationalStatus != OperationalStatus.Up) continue;
            foreach (var ua in ni.GetIPProperties().UnicastAddresses)
            {
                if (ua.Address.AddressFamily != AddressFamily.InterNetwork) continue;
                var b = ua.Address.GetAddressBytes();
                if (b[0] == 100 && b[1] >= 64 && b[1] <= 127) return ua.Address; // 100.64.0.0/10 (CGNAT de Tailscale)
            }
        }
        return null;
    }

    public static string NewToken()
    {
        var bytes = RandomNumberGenerator.GetBytes(24);
        return Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
    }

    public async Task StartAsync()
    {
        var ts = TailscaleAddress();
        var builder = WebApplication.CreateSlimBuilder();
        builder.Logging.ClearProviders();
        builder.WebHost.ConfigureKestrel(k =>
        {
            k.Listen(IPAddress.Loopback, _port);
            if (ts is not null) k.Listen(ts, _port);
            k.Limits.MaxRequestBodySize = 16 * 1024;
        });

        var app = builder.Build();
        app.Use(SecurityHeaders);
        app.Use(Authenticate);
        MapStatic(app);
        MapApi(app);

        await app.StartAsync();
        _app = app;
        var urls = new List<string> { $"http://127.0.0.1:{_port}" };
        if (ts is not null) urls.Insert(0, $"http://{ts}:{_port}");
        Urls = urls;
        PairUrl = $"{urls[0]}/#k={_token}";
        Log.Write("servidor remoto en " + string.Join(", ", urls));
    }

    public async ValueTask DisposeAsync()
    {
        if (_app is null) return;
        try { using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(3)); await _app.StopAsync(cts.Token); await _app.DisposeAsync(); }
        catch (Exception ex) { Log.Write("stop server: " + ex.Message); }
        _app = null;
    }

    // ───────────── Seguridad ─────────────

    private static Task SecurityHeaders(HttpContext ctx, Func<Task> next)
    {
        var h = ctx.Response.Headers;
        h["X-Content-Type-Options"] = "nosniff";
        h["Referrer-Policy"] = "no-referrer";
        h["X-Frame-Options"] = "DENY";
        h["Content-Security-Policy"] = "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'";
        h["Cache-Control"] = "no-store";
        return next();
    }

    private async Task Authenticate(HttpContext ctx, Func<Task> next)
    {
        if (!ctx.Request.Path.StartsWithSegments("/api")) { await next(); return; }

        var ip = ctx.Connection.RemoteIpAddress?.ToString() ?? "?";
        if (_failures.TryGetValue(ip, out var f) && f.Count >= 8 && DateTime.UtcNow - f.Since < TimeSpan.FromMinutes(15))
        {
            ctx.Response.StatusCode = 429;
            return;
        }

        var header = ctx.Request.Headers.Authorization.ToString();
        var given = header.StartsWith("Bearer ", StringComparison.Ordinal) ? header[7..] : "";
        if (!CryptographicOperations.FixedTimeEquals(Encoding.UTF8.GetBytes(given), Encoding.UTF8.GetBytes(_token)))
        {
            _failures.AddOrUpdate(ip, _ => (1, DateTime.UtcNow),
                (_, old) => DateTime.UtcNow - old.Since > TimeSpan.FromMinutes(15) ? (1, DateTime.UtcNow) : (old.Count + 1, old.Since));
            Log.Write($"remoto: clave incorrecta desde {ip}");
            ctx.Response.StatusCode = 401;
            return;
        }
        _failures.TryRemove(ip, out _);
        await next();
    }

    // ───────────── Archivos de la app web ─────────────

    private static void MapStatic(WebApplication app)
    {
        var files = new Dictionary<string, (string Resource, string Type)>
        {
            ["/"] = ("web/index.html", "text/html; charset=utf-8"),
            ["/app.js"] = ("web/app.js", "text/javascript; charset=utf-8"),
            ["/app.css"] = ("web/app.css", "text/css; charset=utf-8"),
            ["/manifest.webmanifest"] = ("web/manifest.webmanifest", "application/manifest+json"),
            ["/icon.svg"] = ("web/icon.svg", "image/svg+xml"),
            ["/fonts/SpaceGrotesk-Bold.ttf"] = ("web/fonts/SpaceGrotesk-Bold.ttf", "font/ttf"),
            ["/fonts/SpaceGrotesk-Medium.ttf"] = ("web/fonts/SpaceGrotesk-Medium.ttf", "font/ttf"),
            ["/fonts/JetBrainsMono-Regular.ttf"] = ("web/fonts/JetBrainsMono-Regular.ttf", "font/ttf"),
            ["/fonts/JetBrainsMono-Bold.ttf"] = ("web/fonts/JetBrainsMono-Bold.ttf", "font/ttf"),
        };
        // La app Android (sin secretos dentro): se instala abriendo esta dirección desde el celular.
        app.MapGet("/relevo.apk", async ctx =>
        {
            var apk = Path.Combine(AppContext.BaseDirectory, "relevo.apk");
            if (!File.Exists(apk)) { ctx.Response.StatusCode = 404; return; }
            ctx.Response.ContentType = "application/vnd.android.package-archive";
            ctx.Response.Headers.ContentDisposition = "attachment; filename=Relevo.apk";
            await ctx.Response.SendFileAsync(apk);
        });
        var asm = Assembly.GetExecutingAssembly();
        foreach (var (path, (res, type)) in files)
        {
            app.MapGet(path, async ctx =>
            {
                await using var s = FontKit.OpenResource(res);
                if (s is null) { ctx.Response.StatusCode = 404; return; }
                ctx.Response.ContentType = type;
                if (type.StartsWith("font/")) ctx.Response.Headers.CacheControl = "public, max-age=604800";
                await s.CopyToAsync(ctx.Response.Body);
            });
        }
    }

    // ───────────── API ─────────────

    private sealed record SelectBody(string? AccountId);
    private sealed record ResumeBody(string? SessionId, string? AccountId, bool AllowCopy, bool AllowTrust, bool Autopilot);
    private sealed record PilotBody(bool On);
    private sealed record NewBody(string? AccountId, string? Folder, string? NewFolder, string? Prompt, bool Autopilot, string? Model, string? Branch, bool GitInit);

    private static readonly string Documents = Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);

    /// <summary>Carpetas donde se puede abrir un chat nuevo: las de tus conversaciones y Documentos.</summary>
    private static List<string> AllowedFolders() =>
        ChatCatalog.Recent(200).Select(c => c.Cwd).Where(d => !string.IsNullOrEmpty(d))
            .Select(d => d!.TrimEnd('\\'))
            .Prepend(Documents)
            .Where(Directory.Exists)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .Take(30).ToList();

    private void MapApi(WebApplication app)
    {
        app.MapGet("/api/state", () =>
        {
            var snap = _backend.Snapshot;
            var accounts = snap.Accounts.Select(a =>
            {
                var u = UsageInfo.Load(a.NormalizedDir);
                return new
                {
                    id = a.Id,
                    label = a.Label,
                    isSystem = a.IsSystem,
                    active = a.Id == snap.ActiveId,
                    updatedAt = u?.UpdatedAt.ToUnixTimeMilliseconds(),
                    fiveHour = Window(u?.FiveHour),
                    sevenDay = Window(u?.SevenDay),
                };
            }).ToList();

            var chats = ChatCatalog.Recent(120).Select(c => new
            {
                sessionId = c.SessionId,
                title = c.Title,
                folder = c.Folder,
                ownerId = snap.Accounts.FirstOrDefault(a => a.OrgUuid is not null && a.OrgUuid == c.OwnerOrg)?.Id,
                lastActivity = c.LastActivity.ToUnixTimeMilliseconds(),
                activeNow = c.ActiveNow,
            }).ToList();

            var launches = Launcher.Recent.Take(10).Select(LaunchDto).ToList();
            var apk = File.Exists(Path.Combine(AppContext.BaseDirectory, "relevo.apk"));
            var folders = Demo.On
                ? new[] { "tienda-web", "api-reservas", "app-movil" }.Select(n => new { path = @"C:\proyectos\" + n, name = n, git = true }).ToList()
                : AllowedFolders().Select(d => new { path = d, name = Path.GetFileName(d) is { Length: > 0 } n ? n : d, git = Launcher.IsGitRepo(d) }).ToList();
            return Results.Json(new { pc = Demo.On ? "MI-PC" : Environment.MachineName, error = snap.Error, apk, accounts, chats, launches, folders, models = Launcher.Models });
        });

        app.MapPost("/api/select", async (SelectBody body) =>
        {
            if (string.IsNullOrWhiteSpace(body.AccountId) || _backend.Snapshot.Accounts.All(a => a.Id != body.AccountId))
                return Results.BadRequest(new { error = "Cuenta desconocida." });
            var err = await _backend.SelectAccountAsync(body.AccountId);
            return err is null ? Results.Ok(new { ok = true }) : Results.Json(new { error = err }, statusCode: 502);
        });

        app.MapPost("/api/resume", (ResumeBody body) =>
        {
            var snap = _backend.Snapshot;
            var acct = snap.Accounts.FirstOrDefault(a => a.Id == body.AccountId);
            if (acct is null) return Results.BadRequest(new { error = "Cuenta desconocida." });
            // La carpeta y el título salen del disco, nunca del cliente.
            var chat = body.SessionId is null ? null : ChatCatalog.Find(body.SessionId);
            if (chat is null) return Results.NotFound(new { error = "No encontré esa conversación en la PC." });

            try
            {
                var launch = Launcher.Start(acct, chat.SessionId, chat.Cwd, chat.Title, body.AllowCopy, body.AllowTrust, body.Autopilot);
                _backend.Notify($"Desde el celular: «{chat.Title}» se abrió con {acct.Label}.");
                return Results.Ok(LaunchDto(launch));
            }
            catch (Exception ex) { return Results.Json(new { error = ex.Message }, statusCode: 500); }
        });

        app.MapGet("/api/launch/{id}", (string id) =>
            Launcher.Get(id) is { } l ? Results.Ok(LaunchDto(l)) : Results.NotFound());

        // Chat nuevo: en una carpeta conocida o en una carpeta nueva dentro de Documentos.
        app.MapPost("/api/new", (NewBody body) =>
        {
            var acct = _backend.Snapshot.Accounts.FirstOrDefault(a => a.Id == body.AccountId);
            if (acct is null) return Results.BadRequest(new { error = "Cuenta desconocida." });
            string dir;
            if (!string.IsNullOrWhiteSpace(body.NewFolder))
            {
                var name = new string(body.NewFolder.Trim().Where(ch => char.IsLetterOrDigit(ch) || ch is ' ' or '-' or '_' or '.').ToArray()).Trim(' ', '.');
                if (name.Length is 0 or > 60) return Results.BadRequest(new { error = "Nombre de carpeta no válido (letras, números, espacio, - _ .)." });
                dir = Path.Combine(Documents, name);
                Directory.CreateDirectory(dir);
            }
            else
            {
                dir = AllowedFolders().FirstOrDefault(d => string.Equals(d, body.Folder?.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase)) ?? "";
                if (dir.Length == 0) return Results.BadRequest(new { error = "Elige una carpeta de la lista." });
            }
            try
            {
                // Proyecto desde cero: si se pidió, se inicia git para poder trabajar en ramas.
                if (body.GitInit && !Launcher.IsGitRepo(dir))
                {
                    Git.Run(dir, "init");
                    Git.Run(dir, "commit", "--allow-empty", "-m", "Proyecto creado con Relevo"); // el worktree de la rama necesita un commit
                }
                var launch = Launcher.StartNew(acct, dir, body.Prompt ?? "", body.Autopilot, body.Model, body.Branch);
                _backend.Notify($"Desde el celular: chat nuevo en «{Path.GetFileName(dir)}» con {acct.Label}.");
                return Results.Ok(LaunchDto(launch));
            }
            catch (Exception ex) { return Results.Json(new { error = ex.Message }, statusCode: 500); }
        });

        // Reintentar un relevo fallido o cerrado, con los mismos datos.
        app.MapPost("/api/launch/{id}/retry", (string id) =>
        {
            if (Launcher.Get(id) is not { } old) return Results.NotFound(new { error = "Ese relevo ya no existe." });
            var acct = _backend.Snapshot.Accounts.FirstOrDefault(a => a.Id == old.AccountId);
            if (acct is null) return Results.BadRequest(new { error = "La cuenta ya no está disponible." });
            var chat = ChatCatalog.Find(old.SessionId);
            try { return Results.Ok(LaunchDto(Launcher.Retry(old, acct, chat?.Cwd))); }
            catch (Exception ex) { return Results.Json(new { error = ex.Message }, statusCode: 500); }
        });

        // Encender o pausar el piloto automático de una sesión abierta desde aquí.
        app.MapPost("/api/launch/{id}/pilot", (string id, PilotBody body) =>
        {
            if (Launcher.Get(id) is not { } l) return Results.NotFound();
            l.Autopilot = body.On;
            if (body.On && l.Pilot is "off" or "stuck" or "done") { l.Pilot = "waiting"; l.PilotNote = null; l.Nudges = 0; l.Answers = 0; }
            Log.Write($"piloto {id}: {(body.On ? "encendido" : "pausado")}");
            return Results.Ok(LaunchDto(l));
        });
    }

    private static object? Window(UsageWindow? w) => w is null ? null : new
    {
        pct = w.Effective,
        resetsAt = w.HasReset ? null : w.ResetsAt?.ToUnixTimeMilliseconds(),
    };

    private static object LaunchDto(Launch l) => new
    {
        id = l.Id,
        sessionId = l.SessionId,
        title = l.Title,
        account = l.AccountLabel,
        status = l.Status,
        detail = l.Detail,
        link = l.Link,
        startedAt = l.StartedAt.ToUnixTimeMilliseconds(),
        autopilot = l.Autopilot,
        pilot = l.Pilot,
        pilotNote = l.PilotNote,
        nudges = l.Nudges,
        maxNudges = Pilot.MaxNudges,
    };
}
