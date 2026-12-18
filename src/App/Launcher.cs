using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;

namespace ClaudeBandeja;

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

    public static Launch Start(ClaudeAccount account, string sessionId, string? cwd, string title, bool allowCopy, bool allowTrust)
    {
        if (Demo.On) throw new InvalidOperationException("Modo demo: las conversaciones son de ejemplo y no se pueden abrir.");
        if (!SafeId.IsMatch(sessionId)) throw new ArgumentException("ID de sesión no válido.");
        var dir = cwd is not null && Directory.Exists(cwd) ? cwd : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var safeTitle = new string(account.Label.Where(ch => char.IsLetterOrDigit(ch) || ch is '@' or '.' or '-' or '_').ToArray());

        var psi = new ProcessStartInfo("cmd.exe",
            $"/k title Claude - {safeTitle} & claude --resume {sessionId} --remote-control")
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
        };
        var p = Process.Start(psi) ?? throw new InvalidOperationException("No se pudo abrir la consola.");
        launch.Pid = p.Id;
        All[launch.Id] = launch;
        Log.Write($"retomar {sessionId} con {account.Id} en {dir} (copia={allowCopy}, confianza={allowTrust}) pid={p.Id}");
        _ = Task.Run(() => WatchAsync(launch, p));
        return launch;
    }

    private static async Task WatchAsync(Launch l, Process p)
    {
        var deadline = DateTime.Now.AddMinutes(3);
        bool copyAnswered = false, trustAnswered = false, askedLink = false;
        DateTime? quietSince = null;
        try
        {
            while (DateTime.Now < deadline)
            {
                await Task.Delay(1000);
                if (p.HasExited) { l.Status = "closed"; l.Detail = "La consola se cerró."; return; }

                var text = ConsoleIo.ReadTail(l.Pid, 70);
                if (text is null) continue;

                var link = LinkRx.Matches(text).Select(m => m.Value).LastOrDefault();
                if (link is not null)
                {
                    l.Link = link;
                    l.Status = "remote";
                    l.Detail = null;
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
                        l.Detail = $"Copiando la conversación a {l.AccountLabel}…";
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
            }
            if (l.Link is null) { l.Status = "error"; l.Detail ??= "No apareció el enlace de Remote Control. Revisa la consola en la PC."; }
        }
        catch (Exception ex)
        {
            l.Status = "error";
            l.Detail = ex.Message;
            Log.Write("watch: " + ex);
        }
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

    public static string? ReadTail(int pid, int lines)
    {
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
