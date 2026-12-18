using Relevo.Shared;

namespace Relevo;

/// <summary>
/// Ícono de bandeja + panel. Lee el consumo que guarda el medidor, avisa antes de llegar al límite
/// y permite cambiar de cuenta y retomar la sesión con Remote Control con un clic.
/// No cambia de cuenta por sí sola.
/// </summary>
internal sealed class TrayApp : ApplicationContext, IRemoteBackend
{
    private readonly NotifyIcon _icon;
    private readonly PanelForm _panel;
    private readonly AppSettings _settings;
    private readonly System.Windows.Forms.Timer _timer;
    private readonly ToolStripMenuItem _enabledItem;

    private volatile AccountsSnapshot _snap = new();
    private RemoteServer? _server;
    private Dictionary<string, UsageInfo?> _usage = new();
    private Dictionary<string, MeterState> _meters = new();
    private List<ChatInfo> _sessions = new();
    private bool _busy;
    private string? _message;
    private int _tick;
    private Icon? _currentIcon;

    public TrayApp(bool showPanelOnStart = false)
    {
        _settings = AppSettings.Load();
        _panel = new PanelForm();
        Launcher.PilotNotice += (_, msg) => { if (_panel.IsHandleCreated) _panel.BeginInvoke(() => Notify("Piloto automático", msg, ToolTipIcon.Info)); };
        _ = _panel.Handle; // crea el handle en el hilo de UI

        _enabledItem = new ToolStripMenuItem("Vigilancia activada") { CheckOnClick = true, Checked = _settings.Enabled };
        _enabledItem.CheckedChanged += (_, _) => SetEnabled(_enabledItem.Checked);
        var menu = new ContextMenuStrip();
        menu.Items.Add("Abrir panel", null, (_, _) => ShowPanel());
        menu.Items.Add(_enabledItem);
        menu.Items.Add("Abrir registro", null, (_, _) => OpenLog());
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Salir", null, (_, _) => ExitApp());

        _icon = new NotifyIcon
        {
            Text = "Relevo",
            ContextMenuStrip = menu,
            Visible = true,
        };
        _icon.MouseClick += (_, e) => { if (e.Button == MouseButtons.Left) TogglePanel(); };
        _icon.BalloonTipClicked += (_, _) => ShowPanel();

        _panel.WatchToggled += SetEnabled;
        _panel.UseAccount += a => _ = UseAccountAsync(a);
        _panel.ConnectMeter += ConnectMeter;
        _panel.DisconnectMeter += DisconnectMeter;
        _panel.ResumeSession += Resume;
        _panel.AutostartChanged += on => { try { Autostart.Enabled = on; } catch (Exception ex) { Fail("No pude cambiar el inicio con Windows: " + ex.Message); } };
        _panel.RefreshRequested += () => _ = RefreshAsync(full: true);
        _panel.Exit += ExitApp;
        _panel.RemoteToggled += on => _ = SetRemoteAsync(on);
        _panel.ShowQr += ShowQr;
        _panel.NewRemoteKey += () => _ = NewRemoteKeyAsync();

        UpdateIcon();
        _timer = new System.Windows.Forms.Timer { Interval = 15_000 };
        _timer.Tick += (_, _) => _ = RefreshAsync(full: false);
        _timer.Start();
        _ = FirstRunAsync(showPanelOnStart);
    }

    /// <summary>Llamado desde otro hilo cuando se abre el exe otra vez: muestra el panel.</summary>
    public void RequestShowPanel()
    {
        try { _panel.BeginInvoke(ShowPanel); } catch (Exception ex) { Log.Write("show request: " + ex.Message); }
    }

    private async Task FirstRunAsync(bool showPanel)
    {
        await RefreshAsync(full: true);
        if (_settings.RemoteEnabled) await StartServerAsync();
        if (showPanel) { ShowPanel(); return; }
        if (_snap.Accounts.Count > 0 && _meters.Values.Any(m => m != MeterState.Connected))
            Notify("Falta conectar el medidor",
                "Haz clic aquí y pulsa «Conectar medidor de consumo» para ver el uso de tus cuentas.", ToolTipIcon.Info);
    }

    // ───────────── Actualización ─────────────

    private bool _refreshing;
    private bool _pendingFull;

    private async Task RefreshAsync(bool full)
    {
        _tick++;
        if (!_settings.Enabled && !full && !_panel.Visible) return;
        if (_refreshing) { _pendingFull |= full; return; } // no solapar actualizaciones
        _refreshing = true;
        try
        {
            await RefreshCoreAsync(full);
        }
        finally { _refreshing = false; }
        if (_pendingFull) { _pendingFull = false; await RefreshAsync(full: true); }
    }

    private async Task RefreshCoreAsync(bool full)
    {
        try
        {
            if (full || _tick % 4 == 0 || _snap.Accounts.Count == 0)
            {
                var fresh = await Orca.ListAsync();
                // Un fallo puntual de Orca no debe vaciar el panel: se conserva la última lista buena.
                if (fresh.Error is null || _snap.Accounts.Count == 0) _snap = fresh;
                else Log.Write("orca: " + fresh.Error + " (se mantiene la lista anterior)");
                Demo.Orgs = _snap.Accounts.Select(a => a.OrgUuid).ToArray();
            }

            _usage = _snap.Accounts.ToDictionary(a => a.Id, a => UsageInfo.Load(a.NormalizedDir));
            if (!Demo.On) foreach (var a in _snap.Accounts) Meter.UpgradeIfStale(a.ConfigDir);
            _meters = _snap.Accounts.ToDictionary(a => a.Id, a => Meter.StateFor(a.ConfigDir));
            _sessions = ChatCatalog.Recent(3);

            if (_settings.Enabled) CheckAlerts();
        }
        catch (Exception ex) { Log.Write("refresh: " + ex); }
        UpdateIcon();
        if (_panel.Visible) _panel.Render(State());
    }

    private PanelState State() =>
        new(_snap, _usage, _meters, _sessions, _settings.Enabled, SafeAutostart(), _busy, _message,
            _server is not null, _server?.Urls.FirstOrDefault(), RemoteServer.TailscaleAddress() is not null);

    private static bool SafeAutostart() { try { return Autostart.Enabled; } catch { return false; } }

    private void UpdateIcon()
    {
        var active = _snap.Active;
        double? pct = null;
        string tip = "Relevo";
        if (active is not null && _usage.TryGetValue(active.Id, out var u) && u is not null)
        {
            pct = u.FiveHour?.Effective;
            var week = u.SevenDay?.Effective;
            tip = $"{Short(active.Label)}\n5 h: {Pct(pct)} · semana: {Pct(week)}";
        }
        else if (active is not null) tip = $"{Short(active.Label)}\nsin datos de consumo";
        if (!_settings.Enabled) tip += "\n(en pausa)";

        var old = _currentIcon;
        _currentIcon = TrayIcons.Make(pct, _settings.Enabled);
        _icon.Icon = _currentIcon;
        old?.Dispose();
        _icon.Text = tip.Length > 127 ? tip[..127] : tip;

        static string Pct(double? p) => p is null ? "—" : $"{p:0}%";
        static string Short(string s) => s.Length > 40 ? s[..40] : s;
    }

    // ───────────── Avisos ─────────────

    private void CheckAlerts()
    {
        foreach (var acct in _snap.Accounts)
        {
            if (!_usage.TryGetValue(acct.Id, out var u) || u is null) continue;
            if (DateTimeOffset.Now - u.UpdatedAt > TimeSpan.FromHours(12)) continue;

            foreach (var (name, w) in new[] { ("de 5 horas", u.FiveHour), ("semanal", u.SevenDay) })
            {
                var p = w?.Effective;
                if (p is null || w is null) continue;
                var resetKey = w.ResetsAt?.ToUnixTimeSeconds() ?? 0;
                var resetTxt = w.ResetsAt is { } r ? $" Se reinicia {Theme.When(r)}." : "";

                if (p >= 100)
                {
                    if (Once($"{acct.Id}|{name}|full|{resetKey}"))
                        Notify($"Límite {name} alcanzado",
                            $"{acct.Label} llegó al límite.{resetTxt}{OthersSummary(acct)} Abre el panel para cambiar de cuenta y retomar la sesión.",
                            ToolTipIcon.Warning);
                }
                else if (p >= _settings.AlertPercent)
                {
                    if (Once($"{acct.Id}|{name}|warn|{resetKey}"))
                        Notify($"{p:0}% del límite {name}",
                            $"{acct.Label} se acerca al límite.{resetTxt} Buen momento para cerrar la tarea en curso.",
                            ToolTipIcon.Info);
                }
            }
        }
    }

    private string OthersSummary(ClaudeAccount except)
    {
        var parts = _snap.Accounts.Where(a => a.Id != except.Id).Select(a =>
        {
            var p = _usage.TryGetValue(a.Id, out var u) ? u?.FiveHour?.Effective : null;
            return p is null ? $"{a.Label}: sin datos" : $"{a.Label}: {p:0}% usado (5 h)";
        }).ToList();
        return parts.Count == 0 ? "" : " " + string.Join("; ", parts) + ".";
    }

    private bool Once(string key)
    {
        if (_settings.Notified.Contains(key)) return false;
        _settings.Notified.Add(key);
        SaveSettings();
        return true;
    }

    private void Notify(string title, string text, ToolTipIcon kind)
    {
        Log.Write($"aviso: {title} — {text}");
        _icon.ShowBalloonTip(15_000, title, text.Length > 255 ? text[..255] : text, kind);
    }

    // ───────────── Acciones ─────────────

    private void SetEnabled(bool on)
    {
        if (_settings.Enabled == on) return;
        _settings.Enabled = on;
        _enabledItem.Checked = on;
        SaveSettings();
        UpdateIcon();
        if (on) _ = RefreshAsync(full: true);
        else if (_panel.Visible) _panel.Render(State());
    }

    private async Task UseAccountAsync(ClaudeAccount acct)
    {
        await RunBusy(async () =>
        {
            var err = await Orca.SelectAsync(acct.Id);
            _message = err is null
                ? $"Cuenta en uso: {acct.Label}. Los agentes nuevos de Orca usarán esta cuenta. Para seguir trabajando, pulsa «Retomar» en la sesión que quieras."
                : "No se pudo cambiar de cuenta: " + err;
            Log.Write($"cambio manual a {acct.Id}: {(err ?? "ok")}");
        });
    }

    private void ConnectMeter()
    {
        var errors = new List<string>();
        foreach (var a in _snap.Accounts)
        {
            try { Meter.Connect(a.ConfigDir); }
            catch (Exception ex) { errors.Add($"{a.Label}: {ex.Message}"); Log.Write("connect: " + ex); }
        }
        _message = errors.Count == 0
            ? "Medidor conectado. El consumo aparecerá con la próxima respuesta de Claude en cada cuenta."
            : "Algunas cuentas fallaron: " + string.Join("; ", errors);
        _ = RefreshAsync(full: false);
    }

    private void DisconnectMeter()
    {
        foreach (var a in _snap.Accounts)
        {
            try { Meter.Disconnect(a.ConfigDir); }
            catch (Exception ex) { Log.Write("disconnect: " + ex); }
        }
        _message = "Medidor desconectado: se restauró el statusLine original de cada cuenta.";
        _ = RefreshAsync(full: false);
    }

    private void Resume(ChatInfo chat)
    {
        var active = _snap.Active;
        if (active is null) return;
        try
        {
            // Pulsar «Retomar» ya expresa la decisión: la app responde sola a los avisos de copia entre cuentas
            // y de confianza en la carpeta (la conversación ya trabajaba en esa carpeta).
            Launcher.Start(active, chat.SessionId, chat.Cwd, chat.Title, allowCopy: true, allowTrust: true);
            _message = $"Se abrió «{chat.Title}» con {active.Label} y Remote Control.";
        }
        catch (Exception ex) { _message = "No se pudo retomar: " + ex.Message; Log.Write("resume: " + ex); }
        _panel.HidePanel();
    }

    private async Task RunBusy(Func<Task> work)
    {
        if (_busy) return;
        _busy = true;
        if (_panel.Visible) _panel.Render(State());
        try { await work(); }
        catch (Exception ex) { _message = ex.Message; Log.Write("accion: " + ex); }
        finally { _busy = false; }
        await RefreshAsync(full: true);
    }

    private void Fail(string msg)
    {
        _message = msg;
        Log.Write(msg);
        if (_panel.Visible) _panel.Render(State());
    }

    private void SaveSettings()
    {
        try { _settings.Save(); } catch (Exception ex) { Log.Write("save settings: " + ex.Message); }
    }

    // ───────────── Panel ─────────────

    private void TogglePanel()
    {
        if (_panel.Visible) { _panel.HidePanel(); return; }
        // Al hacer clic en el ícono con el panel abierto, el panel se oculta primero (pierde el foco).
        if ((DateTime.Now - _panel.HiddenAt).TotalMilliseconds < 300) return;
        ShowPanel();
    }

    private void ShowPanel()
    {
        _message = null;
        _panel.ShowPanel(State());
        _ = RefreshAsync(full: true);
    }

    private static void OpenLog()
    {
        try
        {
            Directory.CreateDirectory(AppPaths.Root);
            if (!File.Exists(AppPaths.LogFile)) File.WriteAllText(AppPaths.LogFile, "");
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(AppPaths.LogFile) { UseShellExecute = true });
        }
        catch { }
    }

    // ───────────── Acceso desde el celular ─────────────

    AccountsSnapshot IRemoteBackend.Snapshot => _snap;

    async Task<string?> IRemoteBackend.SelectAccountAsync(string accountId)
    {
        var err = await Orca.SelectAsync(accountId);
        Log.Write($"cambio desde el celular a {accountId}: {(err ?? "ok")}");
        _panel.BeginInvoke(() => { _ = RefreshAsync(full: true); });
        return err;
    }

    void IRemoteBackend.Notify(string message) =>
        _panel.BeginInvoke(() => { _message = message; Notify("Relevo", message, ToolTipIcon.Info); });

    [System.Runtime.InteropServices.DllImport("kernel32.dll")]
    private static extern uint SetThreadExecutionState(uint flags);

    /// <summary>Mientras el celular tenga acceso, Windows no suspende la PC (la pantalla sí puede apagarse).</summary>
    private void KeepAwake(bool on)
    {
        const uint ES_CONTINUOUS = 0x80000000, ES_SYSTEM_REQUIRED = 0x1;
        // SetThreadExecutionState se asocia al hilo: siempre se llama desde el hilo de la interfaz.
        _panel.BeginInvoke(() => SetThreadExecutionState(on ? ES_CONTINUOUS | ES_SYSTEM_REQUIRED : ES_CONTINUOUS));
    }

    private async Task StartServerAsync()
    {
        if (_server is not null) return;
        if (string.IsNullOrEmpty(_settings.RemoteToken)) { _settings.RemoteToken = RemoteServer.NewToken(); SaveSettings(); }
        var server = new RemoteServer(this, _settings.RemoteToken!, _settings.RemotePort);
        try
        {
            await server.StartAsync();
            _server = server;
            KeepAwake(true);
        }
        catch (Exception ex)
        {
            await server.DisposeAsync();
            Fail($"No pude abrir el puerto {_settings.RemotePort} para el celular: {ex.Message}");
            Log.Write("server: " + ex);
        }
    }

    private async Task StopServerAsync()
    {
        var s = _server;
        _server = null;
        KeepAwake(false);
        if (s is not null) await s.DisposeAsync();
    }

    private async Task SetRemoteAsync(bool on)
    {
        _settings.RemoteEnabled = on;
        SaveSettings();
        if (on) await StartServerAsync(); else await StopServerAsync();
        if (on && _server is not null && RemoteServer.TailscaleAddress() is null)
            _message = "Acceso activo solo en esta PC: Tailscale no está conectado, el celular no podrá entrar.";
        if (_panel.Visible) _panel.Render(State());
    }

    private async Task NewRemoteKeyAsync()
    {
        _settings.RemoteToken = RemoteServer.NewToken();
        SaveSettings();
        if (_server is not null) { await StopServerAsync(); await StartServerAsync(); }
        _message = "Clave nueva creada: los celulares emparejados antes tendrán que escanear el QR otra vez.";
        if (_panel.Visible) _panel.Render(State());
    }

    private void ShowQr()
    {
        if (_server?.PairUrl is not { } url) return;
        _panel.HidePanel();
        new QrForm(url).Show();
    }

    private void ExitApp()
    {
        _timer.Stop();
        _ = StopServerAsync();
        _icon.Visible = false;
        _icon.Dispose();
        _panel.Close();
        ExitThread();
    }
}
