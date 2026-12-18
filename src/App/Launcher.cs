using Relevo.Shared;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;

namespace Relevo;

/// <summary>Una sesión abierta con Remote Control desde la bandeja o desde el celular.</summary>
internal sealed class Launch
{
    public required string Id { get; init; }
    public required string SessionId { get; init; }
    public required string AccountId { get; init; }
    public required string AccountLabel { get; init; }
    public required string Title { get; init; }
    public DateTimeOffset StartedAt { get; } = DateTimeOffset.Now;
    public int Pid { get; set; }
    /// <summary>starting · copy-needed · trust-needed · copying · ready · remote · closed · error</summary>
    public volatile string Status = "starting";
    public volatile string? Link;
    public volatile string? Detail;
    public bool AllowCopy { get; init; }
    public bool AllowTrust { get; init; }
    public string ConfigDir { get; init; } = "";
    /// <summary>Chat nuevo (no retomado): carpeta y primer mensaje.</summary>
    public bool IsNew { get; init; }
    public string? Cwd { get; init; }
    public string? Prompt { get; init; }
    public string? Model { get; init; }
    public string? Branch { get; init; }

    // ── Piloto automático
    /// <summary>Encendido o pausado (se puede cambiar desde el celular en cualquier momento).</summary>
    public volatile bool Autopilot;
    /// <summary>off · waiting · working · nudged · question · permission · limit · done · stuck · stopped</summary>
    public volatile string Pilot = "off";
    public volatile string? PilotNote;
    public int Nudges;
    public int Answers;
}

/// <summary>
/// Abre <c>claude --resume &lt;id&gt; --remote-control</c> en una consola visible de la PC y la vigila:
/// lee el texto de la consola para detectar el enlace de Remote Control y los avisos de Claude Code
/// (sesión de otra cuenta, confianza en la carpeta). Solo responde a esos avisos si quien pidió la sesión
/// lo autorizó explícitamente (AllowCopy / AllowTrust).
/// </summary>
internal static class Launcher
{
    private static readonly ConcurrentDictionary<string, Launch> All = new();
    private static readonly Regex SafeId = new("^[A-Za-z0-9-]{8,80}$");
    private static readonly Regex LinkRx = new(@"https://claude\.ai/code/session_[A-Za-z0-9_-]+");
    private static readonly Regex CopySelected = new(@"[>❯›]\s*Copy to .+ and continue");
    private static readonly Regex UiReady = new(@"Claude Code v\d|mode on|for shortcuts|/rc active");
    private static readonly Regex TrustNoSelected = new(@"[>❯›]\s*No, exit");

    public static IReadOnlyList<Launch> Recent =>
        All.Values.Where(l => DateTimeOffset.Now - l.StartedAt < TimeSpan.FromHours(6))
                  .OrderByDescending(l => l.StartedAt).ToList();

    public static Launch? Get(string id) => All.TryGetValue(id, out var l) ? l : null;

    /// <summary>Avisos del piloto (límite, permiso pendiente, terminado) para mostrarlos en la bandeja.</summary>
    public static event Action<Launch, string>? PilotNotice;

    public static Launch Start(ClaudeAccount account, string sessionId, string? cwd, string title, bool allowCopy, bool allowTrust, bool autopilot = false)
    {
        if (Demo.On) throw new InvalidOperationException("Modo demo: las conversaciones son de ejemplo y no se pueden abrir.");
        if (!SafeId.IsMatch(sessionId)) throw new ArgumentException("ID de sesión no válido.");
        var dir = cwd is not null && Directory.Exists(cwd) ? cwd : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var safeTitle = new string(account.Label.Where(ch => char.IsLetterOrDigit(ch) || ch is '@' or '.' or '-' or '_').ToArray());

        var psi = new ProcessStartInfo("cmd.exe",
            $"/k title Claude - {safeTitle} & claude --resume {sessionId} --remote-control" + (autopilot ? " --permission-mode auto" : ""))
        {
            UseShellExecute = false,
            CreateNoWindow = false,
            WorkingDirectory = dir,
        };
        if (account.IsSystem) psi.Environment.Remove("CLAUDE_CONFIG_DIR");
        else psi.Environment["CLAUDE_CONFIG_DIR"] = account.ConfigDir;

        var launch = new Launch
        {
            Id = Guid.NewGuid().ToString("n")[..12],
            SessionId = sessionId,
            AccountId = account.Id,
            AccountLabel = account.Label,
            Title = title,
            AllowCopy = allowCopy,
            AllowTrust = allowTrust,
            ConfigDir = account.ConfigDir,
            Autopilot = autopilot,
            Pilot = autopilot ? "waiting" : "off",
        };
        var p = Process.Start(psi) ?? throw new InvalidOperationException("No se pudo abrir la consola.");
        launch.Pid = p.Id;
        All[launch.Id] = launch;
        Log.Write($"retomar {sessionId} con {account.Id} en {dir} (copia={allowCopy}, confianza={allowTrust}, piloto={autopilot}) pid={p.Id}");
        _ = Task.Run(async () =>
        {
            await WatchAsync(launch, p);
            if (launch.Status == "remote") await Pilot.RunAsync(launch, p, n => PilotNotice?.Invoke(launch, n));
        });
        return launch;
    }

    // Menús de selección de Claude Code: línea marcada con ❯/>/› seguida de la opción.
    private static readonly Regex SelectedOption = new(@"^\s*[>❯›]\s*(?:\d+\.\s*)?(?<opt>\S.*)$", RegexOptions.Multiline);
    private static readonly Regex MenuHint = new(@"Enter to (confirm|select|continue)|to navigate|Esc to (cancel|exit)", RegexOptions.IgnoreCase);
    private static readonly Regex UnsafeChoice = new(@"\b(exit|cancel|no|quit|abort|delete|discard|skip|salir|cancelar)\b", RegexOptions.IgnoreCase);
    private static readonly Regex ShellPrompt = new(@"^[A-Za-z]:\\[^>]*>\s*$", RegexOptions.Multiline);

    /// <summary>
    /// Vigila la consola hasta tener el enlace de Remote Control. Reglas generales para que nada lo trabe:
    /// - Avisos conocidos (otra cuenta, confiar en la carpeta): se responden solo si se autorizaron.
    /// - Cualquier otro menú: si la opción marcada es segura (no «salir», «cancelar», «no»…) se confirma;
    ///   si no, se deja quieto y se muestra la pregunta en el celular.
    /// - Si Claude Code se cierra (vuelve el símbolo de cmd) o la consola se cierra, se informa la causa
    ///   con la última línea que había en pantalla.
    /// - El plazo se alarga mientras la pantalla siga cambiando (sesiones grandes tardan en cargar):
    ///   falla tras 4 min sin ningún cambio o 15 min en total.
    /// </summary>
    private static async Task WatchAsync(Launch l, Process p)
    {
        var started = DateTime.Now;
        var lastChange = DateTime.Now;
        string? lastScreen = null;
        bool copyAnswered = false, trustAnswered = false, askedLink = false, sawClaude = false;
        var answeredMenus = new HashSet<string>();
        DateTime? quietSince = null;
        try
        {
            while (DateTime.Now - started < TimeSpan.FromMinutes(15) && DateTime.Now - lastChange < TimeSpan.FromMinutes(4))
            {
                await Task.Delay(1000);
                if (p.HasExited)
                {
                    l.Status = "closed";
                    l.Detail = "La consola se cerró" + (LastLine(lastScreen) is { } ll ? $". Última línea: «{ll}»" : ".");
                    LogScreen(l, lastScreen);
                    return;
                }

                var text = ConsoleIo.ReadTail(l.Pid, 70);
                if (text is null) continue;
                if (text != lastScreen) { lastScreen = text; lastChange = DateTime.Now; }

                var link = LinkRx.Matches(text).Select(m => m.Value).LastOrDefault();
                if (link is not null)
                {
                    l.Link = link;
                    l.Status = "remote";
                    l.Detail = null;
                    return;
                }

                if (UiReady.IsMatch(text) || text.Contains("claude", StringComparison.OrdinalIgnoreCase)) sawClaude = true;
                // Claude Code terminó y volvió el símbolo de cmd: algo lo cerró (error, sesión inexistente…).
                var tailLines = text.Split('\n').Select(x => x.TrimEnd()).Where(x => x.Length > 0).ToList();
                if (sawClaude && DateTime.Now - started > TimeSpan.FromSeconds(8) && tailLines.Count > 0 && ShellPrompt.IsMatch(tailLines[^1]))
                {
                    l.Status = "error";
                    var cause = tailLines.Take(tailLines.Count - 1).LastOrDefault(x => !ShellPrompt.IsMatch(x));
                    l.Detail = "Claude Code se cerró" + (cause is null ? "." : $": «{Trim(cause, 160)}»");
                    LogScreen(l, text);
                    return;
                }

                var dialog = false;
                if (text.Contains("This session belongs to another account"))
                {
                    dialog = true;
                    if (l.AllowCopy && !copyAnswered && CopySelected.IsMatch(text))
                    {
                        copyAnswered = true;
                        l.Status = "copying";
                        l.Detail = $"Copiando la conversación a {l.AccountLabel}… (las grandes tardan unos minutos)";
                        ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
                    }
                    else if (!l.AllowCopy)
                    {
                        l.Status = "copy-needed";
                        l.Detail = "La sesión es de otra cuenta: Claude pide confirmar la copia en la PC.";
                    }
                }
                else if (text.Contains("Yes, I trust this folder"))
                {
                    dialog = true;
                    if (l.AllowTrust && !trustAnswered && TrustNoSelected.IsMatch(text))
                    {
                        trustAnswered = true;
                        l.Detail = "Confirmando la carpeta del proyecto…";
                        ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Down, ConsoleIo.Key.Enter);
                    }
                    else if (!l.AllowTrust)
                    {
                        l.Status = "trust-needed";
                        l.Detail = "Claude pide confiar en la carpeta en la PC.";
                    }
                }
                else if (MenuHint.IsMatch(text) && SelectedOption.Matches(text).LastOrDefault() is { } sel)
                {
                    // Menú desconocido (p. ej. «retomar desde un resumen» en sesiones grandes, avisos de versión…).
                    dialog = true;
                    var opt = sel.Groups["opt"].Value.Trim();
                    var question = QuestionAbove(text, sel.Index);
                    if (DateTime.Now - lastChange < TimeSpan.FromSeconds(2)) continue; // que termine de dibujarse
                    if (UnsafeChoice.IsMatch(opt))
                    {
                        l.Detail = $"Claude Code pregunta en la PC: «{Trim(question ?? opt, 140)}». La opción marcada es «{Trim(opt, 60)}»; no la elegí por seguridad.";
                    }
                    else if (answeredMenus.Add(question + "|" + opt))
                    {
                        l.Detail = $"Claude Code preguntó «{Trim(question ?? "", 100)}»: elegí «{Trim(opt, 60)}».";
                        Log.Write($"lanzamiento {l.Id}: menú «{question}» → «{opt}»");
                        ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
                    }
                }

                if (dialog) { quietSince = null; continue; }

                // La interfaz de Claude Code ya está dibujada (cabecera o pie de la caja de texto): conversación cargada.
                if (!UiReady.IsMatch(text)) continue;
                if (l.Status is "starting" or "copying") { l.Status = "ready"; l.Detail = "Conversación cargada; activando Remote Control…"; }

                // Sin avisos en pantalla: pedimos el enlace una vez que la interfaz esté quieta unos segundos.
                quietSince ??= DateTime.Now;
                if (!askedLink && DateTime.Now - quietSince > TimeSpan.FromSeconds(6))
                {
                    askedLink = true;
                    ConsoleIo.SendText(l.Pid, "/remote-control");
                    await Task.Delay(400);
                    ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
                }
                // Si se pidió y a los 40 s no hay enlace, se vuelve a pedir una vez más.
                else if (askedLink && quietSince is { } q && DateTime.Now - q > TimeSpan.FromSeconds(46) && l.Detail?.Contains("otra vez") != true)
                {
                    l.Detail = "Pidiendo el enlace de Remote Control otra vez…";
                    ConsoleIo.SendText(l.Pid, "/remote-control");
                    await Task.Delay(400);
                    ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
                }
            }
            if (l.Link is null)
            {
                l.Status = "error";
                var last = LastLine(lastScreen);
                l.Detail = "No apareció el enlace de Remote Control" + (last is null ? "." : $". En pantalla: «{last}»");
                LogScreen(l, lastScreen);
            }
        }
        catch (Exception ex)
        {
            l.Status = "error";
            l.Detail = ex.Message;
            Log.Write("watch: " + ex);
        }
    }

    private static string? LastLine(string? screen) =>
        screen?.Split('\n').Select(x => x.Trim()).Where(x => x.Length > 3 && !x.All(c => c is '─' or '━' or '-' or '═')).Select(x => Trim(x, 160)).LastOrDefault();

    private static string? QuestionAbove(string screen, int index)
    {
        var before = screen[..index].Split('\n').Select(x => x.Trim()).Where(x => x.Length > 3 && !x.All(c => c is '─' or '━' or '-' or '═' or '│'));
        return before.LastOrDefault(x => x.EndsWith('?') || x.EndsWith(':')) ?? before.LastOrDefault();
    }

    private static string Trim(string s, int max) => s.Length <= max ? s : s[..(max - 1)] + "…";

    private static void LogScreen(Launch l, string? screen)
    {
        if (screen is null) return;
        var lines = screen.Split('\n').Select(x => x.TrimEnd()).Where(x => x.Length > 0).TakeLast(15);
        Log.Write($"lanzamiento {l.Id} ({l.Status}): últimas líneas de la consola:\n    " + string.Join("\n    ", lines));
    }

    /// <summary>Vuelve a intentar un relevo fallido con los mismos datos.</summary>
    public static Launch Retry(Launch old, ClaudeAccount account, string? cwd) =>
        old.IsNew
            ? StartNew(account, old.Cwd ?? cwd ?? "", old.Prompt ?? "", old.Autopilot || old.Pilot != "off", old.Model, old.Branch)
            : Start(account, old.SessionId, cwd, old.Title, old.AllowCopy, old.AllowTrust, old.Autopilot || old.Pilot != "off");

    /// <summary>
    /// Empieza un chat nuevo de Claude Code en <paramref name="dir"/> con Remote Control. Cuando el enlace
    /// está listo, escribe el primer mensaje (si lo hay) y, si se pidió, arranca el piloto.
    /// </summary>
    public static readonly string[] Models = ["fable", "opus", "sonnet", "haiku"];
    private static readonly Regex SafeBranch = new(@"^[A-Za-z0-9][A-Za-z0-9._/-]{0,59}$");

    public static bool IsGitRepo(string dir) => Directory.Exists(Path.Combine(dir, ".git")) || File.Exists(Path.Combine(dir, ".git"));

    public static Launch StartNew(ClaudeAccount account, string dir, string prompt, bool autopilot, string? model = null, string? branch = null)
    {
        model = string.IsNullOrWhiteSpace(model) ? null : model.Trim().ToLowerInvariant();
        if (model is not null && !Models.Contains(model)) throw new ArgumentException("Modelo no válido.");
        branch = string.IsNullOrWhiteSpace(branch) ? null : branch.Trim();
        if (branch is not null && (!SafeBranch.IsMatch(branch) || branch.Contains("..")))
            throw new ArgumentException("Nombre de rama no válido (letras, números, . _ / -).");
        if (branch is not null && !IsGitRepo(dir)) throw new ArgumentException("Esa carpeta no es un repositorio git: deja la rama vacía.");
        if (Demo.On) throw new InvalidOperationException("Modo demo: no se pueden abrir chats.");
        if (!Directory.Exists(dir)) throw new DirectoryNotFoundException("La carpeta no existe en la PC.");
        // Una sola línea: un salto de línea enviaría el mensaje a medias.
        prompt = string.Join(' ', (prompt ?? "").Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        if (prompt.Length > 4000) prompt = prompt[..4000];
        var safeTitle = new string(account.Label.Where(ch => char.IsLetterOrDigit(ch) || ch is '@' or '.' or '-' or '_').ToArray());
        var repoDir = dir;
        // La rama va en un worktree aparte (junto al repositorio): tu carpeta de trabajo y sus cambios no se tocan.
        if (branch is not null) dir = Git.EnsureWorktree(dir, branch);

        var psi = new ProcessStartInfo("cmd.exe",
            $"/k title Claude - {safeTitle} & claude --remote-control"
            + (autopilot ? " --permission-mode auto" : "")
            + (model is not null ? " --model " + model : "")
            )
        {
            UseShellExecute = false,
            CreateNoWindow = false,
            WorkingDirectory = dir,
        };
        if (account.IsSystem) psi.Environment.Remove("CLAUDE_CONFIG_DIR");
        else psi.Environment["CLAUDE_CONFIG_DIR"] = account.ConfigDir;

        var title = prompt.Length > 0 ? Trim(prompt, 80) : "Chat nuevo en " + Path.GetFileName(dir.TrimEnd('\\', '/'));
        var launch = new Launch
        {
            Id = Guid.NewGuid().ToString("n")[..12],
            SessionId = "nuevo",
            AccountId = account.Id,
            AccountLabel = account.Label,
            Title = title,
            AllowCopy = false,
            AllowTrust = true,
            ConfigDir = account.ConfigDir,
            IsNew = true,
            Cwd = repoDir,
            Prompt = prompt,
            Model = model,
            Branch = branch,
            Autopilot = autopilot,
            Pilot = autopilot ? "waiting" : "off",
        };
        var p = Process.Start(psi) ?? throw new InvalidOperationException("No se pudo abrir la consola.");
        launch.Pid = p.Id;
        All[launch.Id] = launch;
        Log.Write($"chat nuevo con {account.Id} en {dir} (modelo={model ?? "predeterminado"}, rama={branch ?? "-"}, piloto={autopilot}) pid={p.Id}");
        _ = Task.Run(async () =>
        {
            await WatchAsync(launch, p);
            if (launch.Status != "remote") return;
            if (prompt.Length > 0)
            {
                await Task.Delay(1500);
                ConsoleIo.SendText(launch.Pid, prompt);
                await Task.Delay(500);
                ConsoleIo.SendKeys(launch.Pid, ConsoleIo.Key.Enter);
                launch.Detail = "Primer mensaje enviado. Sigue desde la app de Claude.";
            }
            await Pilot.RunAsync(launch, p, n => PilotNotice?.Invoke(launch, n));
        });
        return launch;
    }
}

/// <summary>Operaciones de git que necesita Relevo (con su propia entrada/salida, sin consola).</summary>
internal static class Git
{
    public static string Run(string dir, params string[] args)
    {
        var psi = new ProcessStartInfo("git") { WorkingDirectory = dir, CreateNoWindow = true, UseShellExecute = false,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true };
        foreach (var a in args) psi.ArgumentList.Add(a);
        using var p = Process.Start(psi) ?? throw new InvalidOperationException("No se pudo ejecutar git.");
        p.StandardInput.Close();
        var outT = p.StandardOutput.ReadToEndAsync();
        var err = p.StandardError.ReadToEnd();
        if (!p.WaitForExit(30000)) { try { p.Kill(true); } catch { } throw new TimeoutException("git tardó demasiado."); }
        if (p.ExitCode != 0) throw new InvalidOperationException("git " + args[0] + ": " + err.Trim());
        return outT.Result;
    }

    /// <summary>
    /// Devuelve la carpeta de un worktree para <paramref name="branch"/>: «&lt;repo&gt;.worktrees\&lt;rama&gt;».
    /// Si ya existe se reutiliza; si la rama existe se usa, si no se crea desde el HEAD actual.
    /// </summary>
    public static string EnsureWorktree(string repo, string branch)
    {
        repo = repo.TrimEnd('\\', '/');
        var path = Path.Combine(Path.GetDirectoryName(repo) ?? repo, Path.GetFileName(repo) + ".worktrees", branch.Replace('/', '-'));
        if (Directory.Exists(path) && (File.Exists(Path.Combine(path, ".git")) || Directory.Exists(Path.Combine(path, ".git")))) return path;
        var exists = Run(repo, "branch", "--list", branch).Trim().Length > 0;
        if (exists) Run(repo, "worktree", "add", path, branch);
        else Run(repo, "worktree", "add", "-b", branch, path);
        Log.Write($"worktree {branch} en {path}");
        return path;
    }
}

/// <summary>
/// Piloto automático: mantiene la sesión avanzando sin que tengas que estar frente a la PC.
/// - Arranca Claude Code con <c>--permission-mode auto</c>: Claude Code aprueba solo lo seguro y lo riesgoso
///   lo sigue preguntando. El piloto NO aprueba esos permisos: avisa para que decidas tú (celular o PC).
/// - Si Claude hace una pregunta de opciones, elige la que está marcada (la recomendada).
/// - Si Claude termina su turno sin haber acabado, le pide que continúe (con tope y sin repetir en bucle).
/// - Si la cuenta llega al límite, espera a que se reinicie esa misma cuenta y sigue. No cambia de cuenta.
/// - Termina cuando Claude responde [[FIN]] o al llegar al tope de empujones.
/// </summary>
internal static class Pilot
{
    public const int MaxNudges = 40;
    public const int MaxAnswers = 40;
    private const string Nudge =
        "Piloto automático de Relevo: continúa con el siguiente paso sin esperar mi confirmación. " +
        "Si hay que elegir, elige la opción que recomiendes y sigue. Verifica lo que hagas. " +
        "Cuando todo el trabajo esté terminado y verificado, responde solo la palabra FIN entre dos pares de corchetes.";

    private static readonly Regex Busy = new(@"esc to interrupt|Compacting conversation", RegexOptions.IgnoreCase);
    private static readonly Regex Question = new(@"Enter to select|to navigate · Esc", RegexOptions.IgnoreCase);
    private static readonly Regex Permission = new(@"Do you want to (proceed|make this edit|create|allow|run)|Allow this", RegexOptions.IgnoreCase);
    private static readonly Regex Limit = new(@"hit your (usage )?limit|usage limit reached|limit reached|out of (extra )?usage|rate limit", RegexOptions.IgnoreCase);
    private static readonly Regex Done = new(@"\[\[\s*FIN\s*\]\]");

    public static async Task RunAsync(Launch l, Process p, Action<string> notify)
    {
        string? lastScreen = null;
        var stableSince = DateTime.Now;
        var lastAction = DateTime.Now;
        var idleNudgesInRow = 0;
        var noticed = "";
        var footerLogged = false;
        void Notice(string key, string msg) { if (noticed == key) return; noticed = key; notify(msg); }

        try
        {
            while (true)
            {
                await Task.Delay(3000);
                if (p.HasExited) { l.Pilot = "stopped"; l.PilotNote = "La consola se cerró."; return; }
                if (!l.Autopilot) { if (l.Pilot is not ("done" or "stuck")) l.Pilot = "off"; continue; }
                if (l.Pilot is "done") continue;

                var screen = ConsoleIo.ReadTail(l.Pid, 45);
                if (screen is null) continue;
                var tail = string.Join('\n', screen.Split('\n').TakeLast(22));
                if (!footerLogged)
                {
                    footerLogged = true;
                    var foot = screen.Split('\n').Select(x => x.Trim()).Where(x => x.Length > 0).TakeLast(2);
                    Log.Write($"piloto {l.Id}: pie de la consola → {string.Join(" | ", foot)}");
                }

                if (screen != lastScreen) { lastScreen = screen; stableSince = DateTime.Now; }
                var stableFor = DateTime.Now - stableSince;

                if (Busy.IsMatch(tail))
                {
                    l.Pilot = "working"; l.PilotNote = "Claude está trabajando.";
                    idleNudgesInRow = 0; noticed = "";
                    continue;
                }

                if (Limit.IsMatch(tail))
                {
                    var resume = ResumeTime(l.ConfigDir);
                    l.Pilot = "limit";
                    l.PilotNote = resume is { } r ? $"Cuenta al límite. Sigo sola cuando se reinicie ({Theme.When(r)})." : "Cuenta al límite. Sigo cuando se reinicie.";
                    Notice("limit", $"{l.AccountLabel} llegó al límite. El piloto seguirá al reiniciarse.");
                    if (resume is { } at ? DateTimeOffset.Now < at.AddMinutes(1) : DateTime.Now - lastAction < TimeSpan.FromMinutes(30)) continue;
                    if (!SendNudge(l)) continue;
                    lastAction = DateTime.Now; noticed = "";
                    continue;
                }

                if (Permission.IsMatch(tail))
                {
                    l.Pilot = "permission";
                    l.PilotNote = "Claude pide permiso para algo que el modo auto considera delicado. Apruébalo tú desde la app de Claude o la PC.";
                    Notice("perm", $"Claude pide permiso en «{l.Title}». Revísalo desde la app de Claude.");
                    continue;
                }

                if (Question.IsMatch(tail))
                {
                    if (stableFor < TimeSpan.FromSeconds(4)) continue;
                    if (l.Answers >= MaxAnswers) { Stuck(l, notify, "Demasiadas preguntas seguidas."); continue; }
                    l.Answers++;
                    l.Pilot = "question"; l.PilotNote = "Claude preguntó: elegí la opción recomendada.";
                    ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
                    lastAction = DateTime.Now;
                    continue;
                }

                // Turno terminado: la pantalla quieta, sin trabajo en curso.
                if (stableFor < TimeSpan.FromSeconds(12) || DateTime.Now - lastAction < TimeSpan.FromSeconds(20)) continue;

                if (Done.IsMatch(tail))
                {
                    l.Pilot = "done"; l.PilotNote = "Claude dio el trabajo por terminado.";
                    Notice("done", $"«{l.Title}» terminó.");
                    continue;
                }
                if (l.Nudges >= MaxNudges) { Stuck(l, notify, $"Llegué al tope de {MaxNudges} empujones."); continue; }
                if (idleNudgesInRow >= 3) { Stuck(l, notify, "Claude se detiene sin avanzar; necesita que lo revises."); continue; }

                if (SendNudge(l)) { lastAction = DateTime.Now; idleNudgesInRow++; }
            }
        }
        catch (Exception ex) { l.Pilot = "stopped"; l.PilotNote = ex.Message; Log.Write("piloto: " + ex); }
    }

    private static bool SendNudge(Launch l)
    {
        if (!ConsoleIo.SendText(l.Pid, Nudge)) return false;
        Thread.Sleep(400);
        ConsoleIo.SendKeys(l.Pid, ConsoleIo.Key.Enter);
        l.Nudges++;
        l.Pilot = "nudged"; l.PilotNote = $"Le pedí que continúe ({l.Nudges}/{MaxNudges}).";
        Log.Write($"piloto {l.Id}: continuar #{l.Nudges}");
        return true;
    }

    private static void Stuck(Launch l, Action<string> notify, string why)
    {
        if (l.Pilot == "stuck") return;
        l.Pilot = "stuck"; l.PilotNote = why;
        notify($"Piloto en pausa en «{l.Title}»: {why}");
    }

    /// <summary>Cuándo vuelve a tener cupo la cuenta (la mayor hora de reinicio entre las ventanas llenas).</summary>
    private static DateTimeOffset? ResumeTime(string configDir)
    {
        var u = UsageInfo.Load(AppPaths.NormalizeConfigDir(configDir));
        if (u is null) return null;
        var full = new[] { u.FiveHour, u.SevenDay }.Where(w => w?.Percent >= 99 && w.ResetsAt is not null).Select(w => w!.ResetsAt!.Value).ToList();
        if (full.Count > 0) return full.Max();
        var any = new[] { u.FiveHour?.ResetsAt, u.SevenDay?.ResetsAt }.Where(t => t > DateTimeOffset.Now).ToList();
        return any.Count > 0 ? any.Min() : null;
    }
}

/// <summary>Lectura y escritura en la consola de otro proceso (AttachConsole).</summary>
internal static class ConsoleIo
{
    public enum Key : ushort { Enter = 0x0D, Down = 0x28 }

    private static readonly object Gate = new();

    // Mientras estamos enganchados a una consola ajena, un Ctrl+C en ella no debe cerrar la bandeja.
    static ConsoleIo() => SetConsoleCtrlHandler(IntPtr.Zero, true);

    [DllImport("kernel32.dll")] private static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);

    /// <summary>Solo se engancha a consolas vivas: si la consola se cierra estando enganchados, Windows cerraría también Relevo.</summary>
    private static bool Alive(int pid)
    {
        try { using var pr = Process.GetProcessById(pid); return !pr.HasExited; }
        catch { return false; }
    }

    public static string? ReadTail(int pid, int lines)
    {
        if (!Alive(pid)) return null;
        lock (Gate)
        {
            FreeConsole();
            if (!AttachConsole((uint)pid)) return null;
            var h = IntPtr.Zero;
            try
            {
                h = CreateFile("CONOUT$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
                if (h == INVALID || !GetConsoleScreenBufferInfo(h, out var info)) return null;
                int width = info.dwSize.X;
                int bottom = Math.Max(info.srWindow.Bottom, info.dwCursorPosition.Y);
                int top = Math.Max(0, bottom - lines);
                var sb = new StringBuilder();
                var buf = new StringBuilder(width);
                for (short y = (short)top; y <= bottom && y < info.dwSize.Y; y++)
                {
                    buf.Clear();
                    buf.EnsureCapacity(width);
                    if (ReadConsoleOutputCharacter(h, buf, (uint)width, new COORD { X = 0, Y = y }, out var read))
                        sb.AppendLine(buf.ToString(0, (int)Math.Min(read, (uint)buf.Length)).TrimEnd());
                }
                return sb.ToString();
            }
            finally
            {
                if (h != IntPtr.Zero && h != INVALID) CloseHandle(h);
                FreeConsole();
            }
        }
    }

    public static bool SendKeys(int pid, params Key[] keys) =>
        Write(pid, keys.SelectMany(k => KeyPair((ushort)k, k == Key.Enter ? '\r' : '\0')).ToArray());

    public static bool SendText(int pid, string text) =>
        Write(pid, text.SelectMany(ch => KeyPair(0, ch)).ToArray());

    private static IEnumerable<INPUT_RECORD> KeyPair(ushort vk, char ch)
    {
        foreach (var down in new[] { 1, 0 })
            yield return new INPUT_RECORD
            {
                EventType = 1,
                KeyEvent = new KEY_EVENT_RECORD { bKeyDown = down, wRepeatCount = 1, wVirtualKeyCode = vk, UnicodeChar = ch },
            };
    }

    private static bool Write(int pid, INPUT_RECORD[] records)
    {
        if (!Alive(pid)) return false;
        lock (Gate)
        {
            FreeConsole();
            if (!AttachConsole((uint)pid)) return false;
            var h = IntPtr.Zero;
            try
            {
                h = CreateFile("CONIN$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
                if (h == INVALID) return false;
                foreach (var r in records)
                {
                    WriteConsoleInput(h, new[] { r }, 1, out _);
                    Thread.Sleep(15);
                }
                return true;
            }
            finally
            {
                if (h != IntPtr.Zero && h != INVALID) CloseHandle(h);
                FreeConsole();
            }
        }
    }

    // ── Win32
    private const uint GENERIC_READ = 0x80000000, GENERIC_WRITE = 0x40000000;
    private const uint FILE_SHARE_READ = 1, FILE_SHARE_WRITE = 2, OPEN_EXISTING = 3;
    private static readonly IntPtr INVALID = new(-1);

    [StructLayout(LayoutKind.Sequential)] private struct COORD { public short X, Y; }
    [StructLayout(LayoutKind.Sequential)] private struct SMALL_RECT { public short Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    private struct CONSOLE_SCREEN_BUFFER_INFO
    {
        public COORD dwSize, dwCursorPosition;
        public ushort wAttributes;
        public SMALL_RECT srWindow;
        public COORD dwMaximumWindowSize;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct KEY_EVENT_RECORD
    {
        public int bKeyDown;
        public ushort wRepeatCount, wVirtualKeyCode, wVirtualScanCode;
        public char UnicodeChar;
        public uint dwControlKeyState;
    }
    [StructLayout(LayoutKind.Explicit, CharSet = CharSet.Unicode)]
    private struct INPUT_RECORD
    {
        [FieldOffset(0)] public ushort EventType;
        [FieldOffset(4)] public KEY_EVENT_RECORD KeyEvent;
    }

    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool AttachConsole(uint pid);
    [DllImport("kernel32.dll")] private static extern bool FreeConsole();
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateFile(string name, uint access, uint share, IntPtr sec, uint disp, uint flags, IntPtr tmpl);
    [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] private static extern bool GetConsoleScreenBufferInfo(IntPtr h, out CONSOLE_SCREEN_BUFFER_INFO info);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern bool ReadConsoleOutputCharacter(IntPtr h, StringBuilder buf, uint len, COORD at, out uint read);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern bool WriteConsoleInput(IntPtr h, INPUT_RECORD[] recs, uint len, out uint written);
}
