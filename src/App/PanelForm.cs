using System.Drawing.Drawing2D;

namespace Relevo;

internal sealed record PanelState(
    AccountsSnapshot Snapshot,
    IReadOnlyDictionary<string, UsageInfo?> Usage,
    IReadOnlyDictionary<string, MeterState> Meters,
    IReadOnlyList<ChatInfo> Sessions,
    bool Enabled,
    bool Autostart,
    bool Busy,
    string? Message,
    bool RemoteOn,
    string? RemoteUrl,
    bool TailscaleFound);

/// <summary>Panel emergente junto al reloj, al estilo de los menús rápidos de Windows.</summary>
internal sealed class PanelForm : Form
{
    public event Action<bool>? WatchToggled;
    public event Action<ClaudeAccount>? UseAccount;
    public event Action? ConnectMeter;
    public event Action? DisconnectMeter;
    public event Action<ChatInfo>? ResumeSession;
    public event Action<bool>? AutostartChanged;
    public event Action? RefreshRequested;
    public event Action? Exit;
    public event Action<bool>? RemoteToggled;
    public event Action? ShowQr;
    public event Action? NewRemoteKey;

    private const int LogicalWidth = 372;
    public DateTime HiddenAt { get; private set; }

    public PanelForm()
    {
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        TopMost = true;
        StartPosition = FormStartPosition.Manual;
        BackColor = Theme.Bg;
        DoubleBuffered = true;
        KeyPreview = true;
        Text = "Relevo";
        AutoScaleMode = AutoScaleMode.None;
    }

    protected override CreateParams CreateParams
    {
        get
        {
            var cp = base.CreateParams;
            cp.ClassStyle |= 0x00020000; // CS_DROPSHADOW
            return cp;
        }
    }

    private int S(float v) => (int)Math.Round(v * DeviceDpi / 96f);

    protected override void OnDeactivate(EventArgs e)
    {
        base.OnDeactivate(e);
        HidePanel();
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (e.KeyCode == Keys.Escape) HidePanel();
        if (e.KeyCode == Keys.F5) RefreshRequested?.Invoke();
    }

    public void HidePanel()
    {
        if (!Visible) return;
        Hide();
        HiddenAt = DateTime.Now;
    }

    [System.Runtime.InteropServices.DllImport("uxtheme.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
    private static extern int SetWindowTheme(IntPtr hWnd, string? app, string? idList);

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        // Barra de desplazamiento oscura (Windows 10 1809+); si no existe el tema, queda la normal.
        try { SetWindowTheme(Handle, "DarkMode_Explorer", null); } catch { }
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    public void ShowPanel(PanelState state)
    {
        Render(state);
        Show();
        // Siempre encima (Orca y otras apps no lo tapan) y con foco, para que se cierre al hacer clic fuera.
        const uint SWP_NOMOVE = 0x2, SWP_NOSIZE = 0x1, SWP_SHOWWINDOW = 0x40;
        SetWindowPos(Handle, new IntPtr(-1), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        SetForegroundWindow(Handle);
        Activate();
    }

    private string? _lastSignature;

    /// <summary>Huella de lo que se ve: si no cambió, no se redibuja (evita parpadeos).</summary>
    private static string Signature(PanelState st)
    {
        var sb = new System.Text.StringBuilder();
        sb.Append(st.Snapshot.ActiveId).Append('|').Append(st.Snapshot.Error).Append('|')
          .Append(st.Enabled).Append(st.Autostart).Append(st.Busy).Append('|').Append(st.Message).Append('|')
          .Append(st.RemoteOn).Append(st.RemoteUrl).Append(st.TailscaleFound).Append('|');
        foreach (var a in st.Snapshot.Accounts)
        {
            sb.Append(a.Id).Append(':');
            if (st.Usage.TryGetValue(a.Id, out var u) && u is not null)
                sb.Append(u.FiveHour?.Effective).Append('/').Append(u.FiveHour?.ResetsAt?.ToUnixTimeSeconds())
                  .Append('/').Append(u.SevenDay?.Effective).Append('/').Append(u.SevenDay?.ResetsAt?.ToUnixTimeSeconds())
                  .Append('/').Append(Theme.Ago(u.UpdatedAt));
            sb.Append(st.Meters.TryGetValue(a.Id, out var m) ? m : MeterState.NotConnected).Append(';');
        }
        foreach (var s in st.Sessions) sb.Append(s.SessionId).Append(Theme.Ago(s.LastActivity)).Append(s.Title).Append(';');
        return sb.ToString();
    }

    public void Render(PanelState st)
    {
        var sig = Signature(st);
        if (Visible && sig == _lastSignature) return;
        _lastSignature = sig;
        SuspendLayout();
        foreach (Control c in Controls.Cast<Control>().ToList()) { Controls.Remove(c); c.Dispose(); }

        var W = S(LogicalWidth);
        var pad = S(14);
        var inner = W - pad * 2;
        var y = S(14);

        // ── Encabezado
        Controls.Add(new LogoMark { Bounds = new Rectangle(pad - S(2), y, S(40), S(40)) });
        Controls.Add(new Wordmark("RELEVO") { Bounds = new Rectangle(pad + S(44), y + S(1), inner - S(110), S(24)) });
        var status = !st.Enabled ? "● en pausa · sin avisos"
            : st.Busy ? "● actualizando…"
            : "● vigilando el consumo";
        Controls.Add(new TextLabel(status, Theme.Small, st.Enabled ? Theme.Cyan : Theme.Faint)
        { Bounds = new Rectangle(pad + S(44), y + S(25), inner - S(110), S(16)) });
        var toggle = new ToggleSwitch { Checked = st.Enabled, Bounds = new Rectangle(W - pad - S(46), y + S(8), S(46), S(26)) };
        toggle.CheckedChanged += (_, _) => WatchToggled?.Invoke(toggle.Checked);
        Controls.Add(toggle);
        y += S(56);

        if (st.Snapshot.Error is { } err)
        {
            var c = new Card { Bounds = new Rectangle(pad, y, inner, S(56)) };
            c.Controls.Add(new TextLabel(err, Theme.Body, Theme.Warn)
            { Bounds = new Rectangle(S(12), S(8), inner - S(24), S(40)) });
            Controls.Add(c);
            y += c.Height + S(10);
        }

        // ── Tarjetas de cuenta
        foreach (var acct in st.Snapshot.Accounts)
        {
            var isActive = acct.Id == st.Snapshot.ActiveId;
            st.Usage.TryGetValue(acct.Id, out var usage);
            var meter = st.Meters.TryGetValue(acct.Id, out var m) ? m : MeterState.NotConnected;

            var card = new Card { Highlight = isActive };
            var cw = inner;
            var cy = S(12);

            card.Controls.Add(new TextLabel(acct.Label, Theme.Bold, Theme.Text)
            { Bounds = new Rectangle(S(14), cy, cw - S(130), S(20)) });

            if (isActive)
            {
                card.Controls.Add(new Badge("EN USO") { Bounds = new Rectangle(cw - S(14) - S(64), cy - S(1), S(64), S(22)) });
            }
            else
            {
                var use = new PillButton("Usar") { Bounds = new Rectangle(cw - S(14) - S(70), cy - S(4), S(70), S(30)), Enabled = !st.Busy };
                use.Click += (_, _) => UseAccount?.Invoke(acct);
                card.Controls.Add(use);
            }
            cy += S(22);

            var kind = acct.IsSystem ? "windows" : "orca";
            var sub = usage is null ? kind : $"{kind} · dato {Theme.Ago(usage.UpdatedAt)}";
            card.Controls.Add(new TextLabel(sub, Theme.Small, Theme.Muted)
            { Bounds = new Rectangle(S(14), cy, cw - S(28), S(18)) });
            cy += S(26);

            if (usage is null)
            {
                var msg = meter == MeterState.Connected
                    ? "Sin datos todavía. Aparecerán en cuanto uses Claude Code con esta cuenta."
                    : "Sin datos: conecta el medidor (abajo) para ver el consumo de esta cuenta.";
                card.Controls.Add(new TextLabel(msg, Theme.Body, Theme.Muted)
                { Bounds = new Rectangle(S(14), cy, cw - S(28), S(36)), AutoEllipsis = false });
                cy += S(40);
            }
            else
            {
                card.Controls.Add(new UsageBar("5 horas", usage.FiveHour) { Bounds = new Rectangle(S(14), cy, cw - S(28), S(30)) });
                cy += S(38);
                card.Controls.Add(new UsageBar("Semana", usage.SevenDay) { Bounds = new Rectangle(S(14), cy, cw - S(28), S(30)) });
                cy += S(36);
            }

            if (meter != MeterState.Connected)
            {
                card.Controls.Add(new TextLabel("● Medidor sin conectar en esta cuenta", Theme.Small, Theme.Warn)
                { Bounds = new Rectangle(S(14), cy, cw - S(28), S(18)) });
                cy += S(20);
            }

            card.Bounds = new Rectangle(pad, y, cw, cy + S(8));
            Controls.Add(card);
            y += card.Height + S(10);
        }

        // ── Sesiones recientes (cada una se puede retomar con la cuenta en uso)
        if (st.Sessions.Count > 0)
        {
            var card = new Card();
            var cw = inner;
            var cy = S(12);
            var active = st.Snapshot.Active;
            card.Controls.Add(new TextLabel("Sesiones recientes", Theme.Bold, Theme.Text)
            { Bounds = new Rectangle(S(14), cy, cw - S(28), S(20)) });
            cy += S(22);
            card.Controls.Add(new TextLabel(
                active is null ? "No hay cuenta activa." : $"«Retomar» abre una consola con {active.Label} y Remote Control.",
                Theme.Small, Theme.Muted)
            { Bounds = new Rectangle(S(14), cy, cw - S(28), S(32)), AutoEllipsis = false });
            cy += S(36);

            var first = true;
            foreach (var sess in st.Sessions)
            {
                var owner = st.Snapshot.Accounts.FirstOrDefault(a => a.OrgUuid is not null && a.OrgUuid == sess.OwnerOrg)?.Label ?? "otra cuenta";
                var ownerShort = owner.Contains('@') ? owner[..owner.IndexOf('@')] : owner;
                var when = sess.ActiveNow ? "activa ahora" : Theme.Ago(sess.LastActivity);

                var btnW = S(84);
                card.Controls.Add(new TextLabel(sess.Title, Theme.Body, Theme.Text)
                { Bounds = new Rectangle(S(14), cy, cw - S(28) - btnW - S(8), S(18)) });
                card.Controls.Add(new TextLabel($"{sess.Folder} · {ownerShort} · {when}",
                    Theme.Small, Theme.Muted)
                { Bounds = new Rectangle(S(14), cy + S(18), cw - S(28) - btnW - S(8), S(18)) });

                var target = sess;
                var btn = new PillButton("Retomar", primary: first)
                { Bounds = new Rectangle(cw - S(14) - btnW, cy + S(4), btnW, S(28)), Enabled = active is not null && !st.Busy };
                btn.Click += (_, _) => ResumeSession?.Invoke(target);
                card.Controls.Add(btn);
                cy += S(44);
                first = false;
            }

            card.Bounds = new Rectangle(pad, y, cw, cy + S(4));
            Controls.Add(card);
            y += card.Height + S(10);
        }

        // ── Acceso desde el celular
        {
            var card = new Card();
            var cw = inner;
            var cy = S(12);
            card.Controls.Add(new TextLabel("Celular", Theme.Bold, Theme.Text)
            { Bounds = new Rectangle(S(14), cy, cw - S(80), S(20)) });
            var rt = new ToggleSwitch { Checked = st.RemoteOn, Bounds = new Rectangle(cw - S(14) - S(40), cy - S(1), S(40), S(22)) };
            rt.CheckedChanged += (_, _) => RemoteToggled?.Invoke(rt.Checked);
            card.Controls.Add(rt);
            cy += S(24);

            string info = st.RemoteOn
                ? (st.TailscaleFound ? $"Abierto por Tailscale en {(Demo.On ? "http://100.x.y.z:8787" : st.RemoteUrl)}. La PC no se suspenderá." : "Activo solo en esta PC: conecta Tailscale.")
                : st.TailscaleFound ? "Elige y retoma conversaciones desde el celular, por Tailscale."
                                    : "Necesita Tailscale en la PC y en el celular.";
            card.Controls.Add(new TextLabel(info, Theme.Small, Theme.Muted)
            { Bounds = new Rectangle(S(14), cy, cw - S(28), S(32)), AutoEllipsis = false });
            cy += S(34);

            if (st.RemoteOn)
            {
                var qr = new PillButton("Mostrar QR", primary: true) { Bounds = new Rectangle(S(14), cy, S(120), S(28)) };
                qr.Click += (_, _) => ShowQr?.Invoke();
                card.Controls.Add(qr);
                var nk = new PillButton("Nueva clave") { Bounds = new Rectangle(S(14) + S(128), cy, S(110), S(28)) };
                nk.Click += (_, _) => NewRemoteKey?.Invoke();
                card.Controls.Add(nk);
                cy += S(34);
            }

            card.Bounds = new Rectangle(pad, y, cw, cy + S(6));
            Controls.Add(card);
            y += card.Height + S(10);
        }

        // ── Mensaje de la última acción
        if (!string.IsNullOrWhiteSpace(st.Message))
        {
            Controls.Add(new TextLabel(st.Message, Theme.Small, Theme.Warn)
            { Bounds = new Rectangle(pad, y, inner, S(34)), AutoEllipsis = false });
            y += S(38);
        }

        // ── Pie
        var anyMissing = st.Snapshot.Accounts.Any(a => !st.Meters.TryGetValue(a.Id, out var ms) || ms != MeterState.Connected);
        if (anyMissing && st.Snapshot.Accounts.Count > 0)
        {
            var connect = new PillButton("Conectar medidor de consumo", primary: true)
            { Bounds = new Rectangle(pad, y, inner, S(32)), Enabled = !st.Busy };
            connect.Click += (_, _) => ConnectMeter?.Invoke();
            Controls.Add(connect);
            y += S(36);
            Controls.Add(new TextLabel("Se añade al statusLine de cada cuenta, sin quitar el de Orca.", Theme.Small, Theme.Muted)
            { Bounds = new Rectangle(pad, y, inner, S(18)) });
            y += S(26);
        }

        var auto = new ToggleSwitch { Checked = st.Autostart, Bounds = new Rectangle(pad, y + S(3), S(34), S(20)) };
        auto.CheckedChanged += (_, _) => AutostartChanged?.Invoke(auto.Checked);
        Controls.Add(auto);
        Controls.Add(new TextLabel("Iniciar con Windows", Theme.Body, Theme.Text)
        { Bounds = new Rectangle(pad + S(42), y + S(3), S(150), S(20)) });

        var exit = new PillButton("Salir") { Bounds = new Rectangle(W - pad - S(64), y, S(64), S(26)) };
        exit.Click += (_, _) => Exit?.Invoke();
        Controls.Add(exit);
        var refresh = new PillButton("Actualizar") { Bounds = new Rectangle(W - pad - S(64) - S(8) - S(86), y, S(86), S(26)), Enabled = !st.Busy };
        refresh.Click += (_, _) => RefreshRequested?.Invoke();
        Controls.Add(refresh);
        y += S(30);

        if (!anyMissing && st.Snapshot.Accounts.Count > 0)
        {
            var disc = new LinkLabelDark("Desconectar medidor (restaura el statusLine original)");
            disc.Bounds = new Rectangle(pad, y + S(4), inner, S(18));
            disc.Click += (_, _) => DisconnectMeter?.Invoke();
            Controls.Add(disc);
            y += S(24);
        }

        y += S(10);
        // Si no cabe en pantalla (p. ej. 1366×768), el panel se desplaza con la rueda del ratón.
        var maxH = Screen.FromPoint(Cursor.Position).WorkingArea.Height - S(24);
        AutoScroll = y > maxH;
        var h = Math.Min(y, maxH);
        ClientSize = new Size(W + (AutoScroll ? SystemInformation.VerticalScrollBarWidth : 0), h);
        PlaceNearTray();
        using (var path = Theme.Round(new RectangleF(0, 0, ClientSize.Width, h), S(12))) Region = new Region(path);
        ResumeLayout();
        Invalidate(true);
    }

    private void PlaceNearTray()
    {
        var wa = Screen.FromPoint(Cursor.Position).WorkingArea;
        var m = S(12);
        Location = new Point(wa.Right - Width - m, Math.Max(wa.Top + m, wa.Bottom - Height - m));
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e);
        e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using var path = Theme.Round(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), S(12));
        using var pen = new Pen(Theme.Border2);
        e.Graphics.DrawPath(pen, path);
        // Filo luminoso arriba, como un borde de neón.
        using var top = new LinearGradientBrush(new RectangleF(0, 0, Width, 2), Color.FromArgb(0, Theme.Cyan), Color.FromArgb(0, Theme.Cyan), LinearGradientMode.Horizontal)
        {
            InterpolationColors = new ColorBlend
            {
                Colors = [Color.FromArgb(0, Theme.Blue), Color.FromArgb(220, Theme.Cyan), Color.FromArgb(0, Theme.Blue)],
                Positions = [0f, 0.5f, 1f],
            },
        };
        e.Graphics.FillRectangle(top, S(24), 0, Width - S(48), Math.Max(1, S(1) + 1));
    }

    private sealed class Badge : Control
    {
        public Badge(string text)
        {
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            Text = text;
            Font = Theme.Label;
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            var r = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
            using var path = Theme.Round(r, 6 * DeviceDpi / 96f);
            using var fill = new SolidBrush(Color.FromArgb(22, Theme.Cyan));
            using var pen = new Pen(Color.FromArgb(150, Theme.Cyan));
            e.Graphics.FillPath(fill, path);
            e.Graphics.DrawPath(pen, path);
            TextRenderer.DrawText(e.Graphics, Text, Font, Rectangle.Round(r), Theme.Cyan,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
        }
    }

    private sealed class LinkLabelDark : Label
    {
        public LinkLabelDark(string text)
        {
            Text = text;
            Font = Theme.Small;
            ForeColor = Theme.Muted;
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
        }
        protected override void OnMouseEnter(EventArgs e) { ForeColor = Theme.Text; base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { ForeColor = Theme.Muted; base.OnMouseLeave(e); }
    }
}
