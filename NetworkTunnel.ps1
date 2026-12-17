param([switch]$AutoOn, [switch]$Tray)

function Write-Log([string]$m) {
    try {
        $d = Join-Path $env:APPDATA "NetworkTunnel"
        New-Item -ItemType Directory -Path $d -Force | Out-Null
        Add-Content -Path (Join-Path $d "error.log") -Value ("{0}  {1}" -f (Get-Date), $m)
    } catch {}
}
trap { Write-Log ($_ | Out-String); break }

# One copy at a time. Opening the app again just brings the running copy's window up.
$script:Mutex = New-Object System.Threading.Mutex($false, "Local\NetworkTunnelApp")
$got = $false
try { $got = $script:Mutex.WaitOne($(if ($AutoOn) { 5000 } else { 0 })) }
catch [System.Threading.AbandonedMutexException] { $got = $true }
if (-not $got) {
    try { [void][System.Threading.EventWaitHandle]::OpenExisting("Local\NetworkTunnelShow").Set() } catch {}
    exit
}
$script:ShowEvent = New-Object System.Threading.EventWaitHandle($false, [System.Threading.EventResetMode]::AutoReset, "Local\NetworkTunnelShow")

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
# Needed by MainWindow (AppActivator, the dark-title-bar call, system proxy refresh)
$TunnelUiSource = @"
using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace TunnelUi
{
    // ------------------------------------------------------------------ theme
    public static class Theme
    {
        public static readonly Color Bg          = Color.FromArgb(12, 27, 23);
        public static readonly Color Card        = Color.FromArgb(21, 36, 32);
        public static readonly Color CardBorder  = Color.FromArgb(33, 40, 40);
        public static readonly Color Tile        = Color.FromArgb(21, 33, 30);
        public static readonly Color TileBorder  = Color.FromArgb(37, 52, 46);
        public static readonly Color Field       = Color.FromArgb(11, 14, 15);
        public static readonly Color FieldBorder = Color.FromArgb(40, 48, 48);
        public static readonly Color Accent      = Color.FromArgb(34, 197, 94);
        public static readonly Color AccentHi    = Color.FromArgb(74, 222, 128);
        public static readonly Color AccentFill  = Color.FromArgb(24, 46, 36);
        public static readonly Color AccentBorder= Color.FromArgb(36, 119, 68);
        public static readonly Color Text        = Color.FromArgb(238, 241, 246);
        public static readonly Color Soft        = Color.FromArgb(150, 158, 170);
        public static readonly Color Muted       = Color.FromArgb(111, 119, 132);
        public static readonly Color Amber       = Color.FromArgb(245, 176, 65);
        public static readonly Color Danger      = Color.FromArgb(239, 68, 68);

        public static string FontHead = "Segoe UI";
        public static string FontBody = "Segoe UI";
        public static string FontMono = "Consolas";

        public static void InitFonts()
        {
            List<string> names = new List<string>();
            try
            {
                using (InstalledFontCollection c = new InstalledFontCollection())
                {
                    foreach (FontFamily f in c.Families) names.Add(f.Name);
                }
            }
            catch { }
            FontHead = Pick(names, new string[] { "Segoe UI Variable Display", "Segoe UI", "Inter", "Arial", "DejaVu Sans" });
            FontBody = Pick(names, new string[] { "Segoe UI Variable Text", "Segoe UI", "Inter", "Arial", "DejaVu Sans" });
            FontMono = Pick(names, new string[] { "Cascadia Mono", "Consolas", "Courier New", "DejaVu Sans Mono" });
        }

        static string Pick(List<string> names, string[] cands)
        {
            foreach (string c in cands) { if (names.Contains(c)) return c; }
            return cands[cands.Length - 1];
        }

        public static Font Head(float pt, bool bold)
        {
            return new Font(FontHead, pt, bold ? FontStyle.Bold : FontStyle.Regular, GraphicsUnit.Point);
        }
        public static Font Body(float pt, bool bold)
        {
            return new Font(FontBody, pt, bold ? FontStyle.Bold : FontStyle.Regular, GraphicsUnit.Point);
        }
        public static Font Mono(float pt)
        {
            return new Font(FontMono, pt, FontStyle.Regular, GraphicsUnit.Point);
        }

        public static Color A(Color c, int alpha) { return Color.FromArgb(alpha, c.R, c.G, c.B); }

        public static Color Mix(Color a, Color b, double t)
        {
            return Color.FromArgb(
                (int)(a.R + (b.R - a.R) * t),
                (int)(a.G + (b.G - a.G) * t),
                (int)(a.B + (b.B - a.B) * t));
        }

        public static GraphicsPath Round(RectangleF r, float radius)
        {
            float d = radius * 2f;
            if (d > r.Width) d = r.Width;
            if (d > r.Height) d = r.Height;
            GraphicsPath p = new GraphicsPath();
            if (d <= 0.5f) { p.AddRectangle(r); return p; }
            p.AddArc(r.X, r.Y, d, d, 180, 90);
            p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            p.CloseFigure();
            return p;
        }

        [DllImport("dwmapi.dll")]
        static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int val, int size);

        // Dark title bar that blends into the page (Windows 10 2004+ / Windows 11). Silently does nothing elsewhere.
        public static void StyleTitleBar(IntPtr h)
        {
            try
            {
                int one = 1;
                DwmSetWindowAttribute(h, 20, ref one, 4);
                DwmSetWindowAttribute(h, 19, ref one, 4);
                int cap = 0x00171B0C;   // #0c1b17 as COLORREF (BGR)
                DwmSetWindowAttribute(h, 35, ref cap, 4);
                DwmSetWindowAttribute(h, 34, ref cap, 4);
                int txt = 0x00F6F1EE;
                DwmSetWindowAttribute(h, 36, ref txt, 4);
            }
            catch { }
        }

        public static void StyleMenu(ContextMenuStrip m)
        {
            m.Renderer = new DarkRenderer();
            m.BackColor = Color.FromArgb(18, 22, 23);
            m.ForeColor = Text;
            m.ShowImageMargin = false;
            m.Font = Body(9.5f, false);
        }
    }

    class DarkColors : ProfessionalColorTable
    {
        public override Color ToolStripDropDownBackground { get { return Color.FromArgb(18, 22, 23); } }
        public override Color MenuBorder { get { return Color.FromArgb(44, 52, 50); } }
        public override Color MenuItemBorder { get { return Theme.AccentBorder; } }
        public override Color MenuItemSelected { get { return Theme.AccentFill; } }
        public override Color MenuItemSelectedGradientBegin { get { return Theme.AccentFill; } }
        public override Color MenuItemSelectedGradientEnd { get { return Theme.AccentFill; } }
        public override Color ImageMarginGradientBegin { get { return Color.FromArgb(18, 22, 23); } }
        public override Color ImageMarginGradientMiddle { get { return Color.FromArgb(18, 22, 23); } }
        public override Color ImageMarginGradientEnd { get { return Color.FromArgb(18, 22, 23); } }
        public override Color SeparatorDark { get { return Color.FromArgb(44, 52, 50); } }
        public override Color SeparatorLight { get { return Color.FromArgb(44, 52, 50); } }
    }

    class DarkRenderer : ToolStripProfessionalRenderer
    {
        public DarkRenderer() : base(new DarkColors()) { RoundedEdges = false; }

        protected override void OnRenderToolStripBackground(ToolStripRenderEventArgs e)
        {
            using (SolidBrush b = new SolidBrush(Color.FromArgb(18, 22, 23)))
                e.Graphics.FillRectangle(b, e.AffectedBounds);
        }
        protected override void OnRenderImageMargin(ToolStripRenderEventArgs e) { }
        protected override void OnRenderToolStripBorder(ToolStripRenderEventArgs e)
        {
            using (Pen p = new Pen(Color.FromArgb(44, 52, 50)))
                e.Graphics.DrawRectangle(p, 0, 0, e.ToolStrip.Width - 1, e.ToolStrip.Height - 1);
        }
        protected override void OnRenderMenuItemBackground(ToolStripItemRenderEventArgs e)
        {
            if (!e.Item.Selected || !e.Item.Enabled) return;
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(3.5f, 1.5f, e.Item.Width - 7f, e.Item.Height - 3f);
            using (GraphicsPath p = Theme.Round(r, 7f))
            using (SolidBrush b = new SolidBrush(Theme.AccentFill))
            using (Pen pen = new Pen(Theme.AccentBorder))
            {
                e.Graphics.FillPath(b, p);
                e.Graphics.DrawPath(pen, p);
            }
        }
        protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
        {
            e.TextColor = e.Item.Enabled ? Theme.Text : Theme.Muted;
            base.OnRenderItemText(e);
        }
        protected override void OnRenderSeparator(ToolStripSeparatorRenderEventArgs e)
        {
            using (Pen p = new Pen(Color.FromArgb(44, 52, 50)))
                e.Graphics.DrawLine(p, 8, e.Item.Height / 2, e.Item.Width - 8, e.Item.Height / 2);
        }
    }

    public delegate void ChangedHandler();

    public class NotifyCollection : Collection<string>
    {
        public event ChangedHandler Changed;
        void Raise() { if (Changed != null) Changed(); }
        protected override void InsertItem(int i, string s) { base.InsertItem(i, s); Raise(); }
        protected override void RemoveItem(int i) { base.RemoveItem(i); Raise(); }
        protected override void SetItem(int i, string s) { base.SetItem(i, s); Raise(); }
        protected override void ClearItems() { base.ClearItems(); Raise(); }
    }

    // ------------------------------------------------------------------ window with glow + dot-grid background
    public class TunnelForm : Form
    {
        float glow = 0.45f;
        float glowTarget = 0.45f;
        Timer anim;
        Bitmap bgCache;

        public TunnelForm()
        {
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint |
                     ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            BackColor = Theme.Bg;
            ForeColor = Theme.Text;
            anim = new Timer();
            anim.Interval = 30;
            anim.Tick += OnAnim;
        }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ExStyle |= 0x02000000;   // WS_EX_COMPOSITED: smooth painting of many transparent child controls
                return cp;
            }
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            Theme.StyleTitleBar(Handle);
        }

        public float GlowLevel
        {
            get { return glowTarget; }
            set { glowTarget = value; if (!anim.Enabled) anim.Start(); }
        }

        public void SetGlowNow(float v)
        {
            glow = v; glowTarget = v; DropBg(); Invalidate();
        }

        void OnAnim(object s, EventArgs e)
        {
            glow += (glowTarget - glow) * 0.22f;
            if (Math.Abs(glowTarget - glow) < 0.01f) { glow = glowTarget; anim.Stop(); }
            DropBg();
            Invalidate();
        }

        void DropBg() { if (bgCache != null) { bgCache.Dispose(); bgCache = null; } }

        protected override void OnResize(EventArgs e) { DropBg(); base.OnResize(e); }

        void BuildBg()
        {
            int w = Math.Max(1, ClientSize.Width);
            int h = Math.Max(1, ClientSize.Height);
            bgCache = new Bitmap(w, h, PixelFormat.Format32bppPArgb);
            using (Graphics g = Graphics.FromImage(bgCache))
            {
                g.Clear(Theme.Bg);
                g.SmoothingMode = SmoothingMode.AntiAlias;

                float cx = w * 0.58f;
                RectangleF er = new RectangleF(cx - w * 0.70f, -h * 0.42f, w * 1.40f, h * 0.80f);
                using (GraphicsPath p = new GraphicsPath())
                {
                    p.AddEllipse(er);
                    using (PathGradientBrush pg = new PathGradientBrush(p))
                    {
                        pg.CenterPoint = new PointF(cx, er.Y + er.Height * 0.52f);
                        pg.CenterColor = Color.FromArgb((int)(78 * glow), 34, 197, 94);
                        pg.SurroundColors = new Color[] { Color.FromArgb(0, 34, 197, 94) };
                        g.FillPath(pg, p);
                    }
                }

                // faint dot grid fading downwards
                g.SmoothingMode = SmoothingMode.None;
                int fadeH = (int)(h * 0.50f);
                for (int y = 12; y < fadeH; y += 22)
                {
                    int a = (int)(26 * (1.0 - (double)y / fadeH));
                    if (a < 2) continue;
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(a, 255, 255, 255)))
                    {
                        for (int x = 12; x < w; x += 22) g.FillRectangle(b, x, y, 2, 2);
                    }
                }
            }
        }

        protected override void OnPaintBackground(PaintEventArgs e) { }

        protected override void OnPaint(PaintEventArgs e)
        {
            if (bgCache == null) BuildBg();
            e.Graphics.DrawImageUnscaled(bgCache, 0, 0);
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) { DropBg(); if (anim != null) anim.Dispose(); }
            base.Dispose(disposing);
        }
    }

    // ------------------------------------------------------------------ simple building blocks
    public class Card : Control
    {
        int radius = 18;
        Color fill = Theme.Card;
        Color border = Theme.CardBorder;
        bool accent;
        bool topGlow;
        int fillAlpha = 238;

        public Card()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
        }
        public int Radius { get { return radius; } set { radius = value; Invalidate(); } }
        public Color Fill { get { return fill; } set { fill = value; Invalidate(); } }
        public Color Border { get { return border; } set { border = value; Invalidate(); } }
        public bool Accent { get { return accent; } set { accent = value; Invalidate(); } }
        public bool TopGlow { get { return topGlow; } set { topGlow = value; Invalidate(); } }
        public int FillAlpha { get { return fillAlpha; } set { fillAlpha = value; Invalidate(); } }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, radius))
            {
                if (accent)
                {
                    using (LinearGradientBrush lb = new LinearGradientBrush(r, Color.FromArgb(250, Theme.AccentFill), Color.FromArgb(240, Fill), 90f))
                        g.FillPath(lb, p);
                }
                else
                {
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(fillAlpha, fill))) g.FillPath(b, p);
                }
                using (Pen pen = new Pen(accent ? Theme.AccentBorder : border, 1f)) g.DrawPath(pen, p);
            }
            if (topGlow)
            {
                RectangleF gr = new RectangleF(radius, 0f, Width - radius * 2f, 2f);
                if (gr.Width > 4)
                {
                    using (LinearGradientBrush lb = new LinearGradientBrush(gr, Color.Transparent, Color.Transparent, 0f))
                    {
                        ColorBlend cb = new ColorBlend(3);
                        cb.Colors = new Color[] { Color.FromArgb(0, 34, 197, 94), Color.FromArgb(170, 34, 197, 94), Color.FromArgb(0, 34, 197, 94) };
                        cb.Positions = new float[] { 0f, 0.5f, 1f };
                        lb.InterpolationColors = cb;
                        g.FillRectangle(lb, gr);
                    }
                }
            }
        }
    }

    public class SpacedLabel : Control
    {
        float tracking;
        bool wrap;
        StringAlignment align = StringAlignment.Near;
        bool ellipsis;

        public SpacedLabel()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
            SetStyle(ControlStyles.Selectable, false);
        }
        public float Tracking { get { return tracking; } set { tracking = value; Invalidate(); } }
        public bool Wrap { get { return wrap; } set { wrap = value; Invalidate(); } }
        public bool Ellipsis { get { return ellipsis; } set { ellipsis = value; Invalidate(); } }
        public StringAlignment Align { get { return align; } set { align = value; Invalidate(); } }
        public override string Text { get { return base.Text; } set { base.Text = value; Invalidate(); } }
        protected override void OnForeColorChanged(EventArgs e) { base.OnForeColorChanged(e); Invalidate(); }
        protected override void OnFontChanged(EventArgs e) { base.OnFontChanged(e); Invalidate(); }

        protected override void OnPaint(PaintEventArgs e)
        {
            string t = Text;
            if (string.IsNullOrEmpty(t)) return;
            Graphics g = e.Graphics;
            Color col = Enabled ? ForeColor : Theme.A(ForeColor, 110);
            TextFormatFlags f = TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding;
            if (Math.Abs(tracking) < 0.01f)
            {
                if (wrap) f |= TextFormatFlags.WordBreak; else f |= TextFormatFlags.SingleLine | TextFormatFlags.VerticalCenter;
                if (ellipsis) f |= TextFormatFlags.EndEllipsis;
                if (align == StringAlignment.Center) f |= TextFormatFlags.HorizontalCenter;
                else if (align == StringAlignment.Far) f |= TextFormatFlags.Right;
                TextRenderer.DrawText(g, t, Font, ClientRectangle, col, f);
                return;
            }
            // letter-spaced text, drawn character by character
            int total = 0;
            int[] ws = new int[t.Length];
            for (int i = 0; i < t.Length; i++)
            {
                ws[i] = TextRenderer.MeasureText(g, t[i].ToString(), Font, new Size(1000, 1000), TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix).Width;
                if (t[i] == ' ') ws[i] = Math.Max(ws[i], (int)(Font.Size * 0.62f));
                total += ws[i];
            }
            total += (int)Math.Round(tracking * (t.Length - 1));
            float x = 0;
            if (align == StringAlignment.Center) x = (Width - total) / 2f;
            else if (align == StringAlignment.Far) x = Width - total;
            int y = (Height - Font.Height) / 2;
            float acc = x;
            for (int i = 0; i < t.Length; i++)
            {
                if (t[i] != ' ')
                    TextRenderer.DrawText(g, t[i].ToString(), Font, new Point((int)Math.Round(acc), y), col, TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix);
                acc += ws[i] + tracking;
            }
        }
    }

    public class Dot : Control
    {
        int state;
        public Dot()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
        }
        // 0 = off, 1 = busy, 2 = on
        public int State { get { return state; } set { state = value; Invalidate(); } }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Color c = state == 2 ? Theme.Accent : (state == 1 ? Theme.Amber : Color.FromArgb(88, 96, 108));
            float cx = Width / 2f, cy = Height / 2f;
            if (state > 0)
            {
                float hr = Math.Min(Width, Height) / 2f;
                using (GraphicsPath p = new GraphicsPath())
                {
                    p.AddEllipse(cx - hr, cy - hr, hr * 2, hr * 2);
                    using (PathGradientBrush pg = new PathGradientBrush(p))
                    {
                        pg.CenterColor = Color.FromArgb(120, c);
                        pg.SurroundColors = new Color[] { Color.FromArgb(0, c) };
                        g.FillPath(pg, p);
                    }
                }
            }
            float r = Math.Min(Width, Height) * 0.20f;
            using (SolidBrush b = new SolidBrush(c)) g.FillEllipse(b, cx - r, cy - r, r * 2, r * 2);
        }
    }

    public class Shield : Control
    {
        public Shield()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
        }
        bool on;
        public bool On { get { return on; } set { on = value; Invalidate(); } }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Color c = on ? Theme.Accent : Theme.Muted;
            float w = Width, m = w / 2f;
            using (Pen p = new Pen(Theme.A(c, 60), 1f)) g.DrawEllipse(p, 1f, 1f, w - 2f, w - 2f);
            using (SolidBrush b = new SolidBrush(Theme.A(c, 35))) g.FillEllipse(b, 9f, 9f, w - 18f, w - 18f);
            using (Pen p = new Pen(c, 2f)) g.DrawEllipse(p, 9f, 9f, w - 18f, w - 18f);
            using (Pen p = new Pen(c, 2.4f))
            {
                p.LineJoin = LineJoin.Round;
                g.DrawPolygon(p, new PointF[] { new PointF(m, m - 13), new PointF(m + 11, m - 9), new PointF(m + 9, m + 6),
                    new PointF(m, m + 13), new PointF(m - 9, m + 6), new PointF(m - 11, m - 9) });
            }
        }
    }

    public class LogoTile : Control
    {
        public LogoTile()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 12f))
            {
                using (SolidBrush b = new SolidBrush(Theme.Tile)) g.FillPath(b, p);
                using (Pen pen = new Pen(Theme.TileBorder)) g.DrawPath(pen, p);
            }
            float cx = Width / 2f, cy = Height / 2f + 1f;
            float rad = Width * 0.24f;
            using (Pen pen = new Pen(Theme.Accent, Math.Max(2f, Width * 0.075f)))
            {
                pen.StartCap = LineCap.Round; pen.EndCap = LineCap.Round;
                g.DrawArc(pen, cx - rad, cy - rad, rad * 2, rad * 2, -55, 290);
                g.DrawLine(pen, cx, cy - rad - 3f, cx, cy - 1f);
            }
        }
    }

    // ------------------------------------------------------------------ buttons
    public enum PillStyle { Primary, Danger, Ghost, Accent }

    public class PillButton : Control
    {
        PillStyle style = PillStyle.Ghost;
        bool hover, down;
        int glowPad;
        int radius = 12;

        public PillButton()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable |
                     ControlStyles.StandardClick, true);
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
            TabStop = true;
            Font = Theme.Body(9.5f, true);
        }
        public PillStyle Style { get { return style; } set { style = value; Invalidate(); } }
        public int GlowPad { get { return glowPad; } set { glowPad = value; Invalidate(); } }
        public int Radius { get { return radius; } set { radius = value; Invalidate(); } }
        public override string Text { get { return base.Text; } set { base.Text = value; Invalidate(); } }

        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; down = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { if (e.Button == MouseButtons.Left) { down = true; Focus(); Invalidate(); } base.OnMouseDown(e); }
        protected override void OnMouseUp(MouseEventArgs e) { down = false; Invalidate(); base.OnMouseUp(e); }
        protected override void OnEnabledChanged(EventArgs e) { hover = false; down = false; Invalidate(); base.OnEnabledChanged(e); }
        protected override bool IsInputKey(Keys keyData) { return keyData == Keys.Enter || keyData == Keys.Space || base.IsInputKey(keyData); }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode == Keys.Enter || e.KeyCode == Keys.Space) { OnClick(EventArgs.Empty); e.Handled = true; }
            base.OnKeyDown(e);
        }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Color fill, border, text;
            bool glow = false;
            switch (style)
            {
                case PillStyle.Primary:
                    fill = down ? Theme.Mix(Theme.Accent, Color.Black, 0.18) : (hover ? Theme.AccentHi : Theme.Accent);
                    border = Color.Transparent; text = Color.FromArgb(4, 28, 14); glow = true; break;
                case PillStyle.Danger:
                    fill = hover ? Color.FromArgb(242, 90, 98) : Color.FromArgb(222, 62, 72);
                    border = Color.FromArgb(248, 113, 113);
                    text = Color.White; break;
                case PillStyle.Accent:
                    fill = hover ? Color.FromArgb(31, 62, 47) : Theme.AccentFill;
                    border = hover ? Color.FromArgb(54, 160, 92) : Theme.AccentBorder;
                    text = Theme.AccentHi; break;
                default:
                    fill = Color.FromArgb(hover ? 26 : 13, 255, 255, 255);
                    border = Color.FromArgb(hover ? 52 : 30, 255, 255, 255);
                    text = Color.FromArgb(214, 219, 227); break;
            }
            if (!Enabled)
            {
                fill = Theme.A(fill, Math.Max(30, fill.A / 2));
                border = Theme.A(border, border.A / 2);
                text = Theme.A(text, 100);
                glow = false;
            }
            RectangleF body = new RectangleF(glowPad + 0.5f, glowPad + 0.5f, Width - glowPad * 2 - 1f, Height - glowPad * 2 - 1f);
            if (glow && glowPad > 0)
            {
                for (int i = glowPad; i >= 1; i--)
                {
                    RectangleF gr = new RectangleF(body.X - i, body.Y - i + 3f, body.Width + i * 2, body.Height + i * 2);
                    using (GraphicsPath gp = Theme.Round(gr, radius + i))
                    using (SolidBrush gb = new SolidBrush(Color.FromArgb(Math.Max(1, (int)(22.0 * (glowPad - i + 1) / (glowPad * 2.0))), 34, 197, 94)))
                        g.FillPath(gb, gp);
                }
            }
            using (GraphicsPath p = Theme.Round(body, radius))
            {
                if (style == PillStyle.Primary && Enabled)
                {
                    using (LinearGradientBrush lb = new LinearGradientBrush(body, Theme.Mix(fill, Color.White, 0.10), fill, 90f))
                        g.FillPath(lb, p);
                }
                else
                {
                    using (SolidBrush b = new SolidBrush(fill)) g.FillPath(b, p);
                }
                if (border.A > 0) using (Pen pen = new Pen(border, 1f)) g.DrawPath(pen, p);
                if (Focused && ShowFocusCues)
                    using (Pen fp = new Pen(Theme.A(Theme.AccentHi, 160), 1f)) g.DrawPath(fp, Theme.Round(RectangleF.Inflate(body, -2.5f, -2.5f), Math.Max(2, radius - 2)));
            }
            Rectangle tr = new Rectangle(glowPad + 6, glowPad, Width - glowPad * 2 - 12, Height - glowPad * 2);
            TextRenderer.DrawText(g, Text, Font, tr, text,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine |
                TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
        }
    }

    // ------------------------------------------------------------------ dropdown
    public class DarkSelect : Control
    {
        public NotifyCollection Items = new NotifyCollection();
        int idx = -1;
        bool hover;
        public string Placeholder = "Choose...";
        public string EmptyText = "Nothing to choose from yet";
        public event EventHandler SelectedIndexChanged;
        public event EventHandler DropDown;

        public DarkSelect()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
            TabStop = true;
            Font = Theme.Body(9.5f, false);
        }

        public int SelectedIndex
        {
            get { return idx; }
            set
            {
                int v = value;
                if (v < -1 || v >= Items.Count) v = -1;
                bool changed = (v != idx);
                idx = v;
                Invalidate();
                if (changed && SelectedIndexChanged != null) SelectedIndexChanged(this, EventArgs.Empty);
            }
        }
        public string SelectedItem { get { return (idx >= 0 && idx < Items.Count) ? Items[idx] : null; } }

        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnEnabledChanged(EventArgs e) { hover = false; Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnMouseClick(MouseEventArgs e) { base.OnMouseClick(e); if (e.Button == MouseButtons.Left) ShowMenu(); }
        protected override bool IsInputKey(Keys k) { return k == Keys.Down || k == Keys.Enter || k == Keys.Space || base.IsInputKey(k); }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode == Keys.Enter || e.KeyCode == Keys.Space || e.KeyCode == Keys.Down) { ShowMenu(); e.Handled = true; }
            base.OnKeyDown(e);
        }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }

        void ShowMenu()
        {
            if (!Enabled) return;
            if (DropDown != null)
            {
                DropDown(this, EventArgs.Empty);
                if (idx >= Items.Count) idx = -1;
            }
            ContextMenuStrip m = new ContextMenuStrip();
            Theme.StyleMenu(m);
            m.MinimumSize = new Size(Width, 0);
            if (Items.Count == 0)
            {
                ToolStripMenuItem none = new ToolStripMenuItem(EmptyText);
                none.Enabled = false;
                m.Items.Add(none);
            }
            else
            {
                for (int i = 0; i < Items.Count; i++)
                {
                    ToolStripMenuItem mi = new ToolStripMenuItem(Items[i]);
                    mi.Tag = i;
                    mi.Padding = new Padding(2, 5, 2, 5);
                    if (i == idx) mi.Font = Theme.Body(9.5f, true);
                    mi.Click += delegate(object s, EventArgs ea) { SelectedIndex = (int)((ToolStripMenuItem)s).Tag; };
                    m.Items.Add(mi);
                }
            }
            m.Show(this, new Point(0, Height + 4));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            int fa = Enabled ? 255 : 150;
            using (GraphicsPath p = Theme.Round(r, 11f))
            {
                using (SolidBrush b = new SolidBrush(Color.FromArgb(fa, hover ? Color.FromArgb(16, 20, 21) : Theme.Field))) g.FillPath(b, p);
                Color bc = (Focused || hover) && Enabled ? Theme.AccentBorder : Theme.FieldBorder;
                using (Pen pen = new Pen(bc)) g.DrawPath(pen, p);
            }
            string t = SelectedItem;
            Color tc = t == null ? Theme.Muted : (Enabled ? Theme.Text : Theme.Soft);
            if (t == null) t = Placeholder;
            Rectangle tr = new Rectangle(14, 0, Width - 44, Height);
            TextRenderer.DrawText(g, t, Font, tr, tc,
                TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
            float cx = Width - 20f, cy = Height / 2f;
            using (Pen cp = new Pen(Enabled ? Theme.Soft : Theme.Muted, 1.8f))
            {
                cp.StartCap = LineCap.Round; cp.EndCap = LineCap.Round; cp.LineJoin = LineJoin.Round;
                g.DrawLines(cp, new PointF[] { new PointF(cx - 4f, cy - 2f), new PointF(cx, cy + 2f), new PointF(cx + 4f, cy - 2f) });
            }
        }
    }

    // ------------------------------------------------------------------ text input
    public class DarkInput : Control
    {
        TextBox tb;
        bool focused;
        bool locked;

        public DarkInput()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            tb = new TextBox();
            tb.BorderStyle = BorderStyle.None;
            tb.BackColor = Theme.Field;
            tb.ForeColor = Theme.Text;
            tb.Font = Theme.Body(9.5f, false);
            tb.GotFocus += delegate { focused = true; Invalidate(); };
            tb.LostFocus += delegate { focused = false; Invalidate(); };
            tb.TextChanged += delegate(object s, EventArgs e) { OnTextChanged(e); };
            Controls.Add(tb);
            Font = tb.Font;
        }
        public override string Text { get { return tb.Text; } set { tb.Text = value; } }
        public bool Locked
        {
            get { return locked; }
            set { locked = value; tb.ReadOnly = value; tb.ForeColor = value ? Theme.Soft : Theme.Text; tb.TabStop = !value; Invalidate(); }
        }
        protected override void OnLayout(LayoutEventArgs e)
        {
            base.OnLayout(e);
            tb.Left = 13;
            tb.Width = Math.Max(10, Width - 26);
            tb.Top = Math.Max(0, (Height - tb.Height) / 2);
        }
        protected override void OnResize(EventArgs e) { base.OnResize(e); PerformLayout(); }
        protected override void OnMouseDown(MouseEventArgs e) { tb.Focus(); base.OnMouseDown(e); }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 11f))
            {
                using (SolidBrush b = new SolidBrush(locked ? Color.FromArgb(180, Theme.Field) : Theme.Field)) g.FillPath(b, p);
                using (Pen pen = new Pen(focused && !locked ? Theme.AccentBorder : Theme.FieldBorder)) g.DrawPath(pen, p);
            }
        }
    }

    // ------------------------------------------------------------------ checkbox
    public class DarkCheck : Control
    {
        bool isChecked;
        bool hover;
        public event EventHandler CheckedChanged;

        public DarkCheck()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
            TabStop = true;
            Font = Theme.Body(9.25f, false);
        }
        public bool Checked
        {
            get { return isChecked; }
            set { if (isChecked == value) return; isChecked = value; Invalidate(); if (CheckedChanged != null) CheckedChanged(this, EventArgs.Empty); }
        }
        public override string Text { get { return base.Text; } set { base.Text = value; Invalidate(); } }
        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnMouseClick(MouseEventArgs e) { base.OnMouseClick(e); if (e.Button == MouseButtons.Left && Enabled) { Focus(); Checked = !Checked; } }
        protected override bool IsInputKey(Keys k) { return k == Keys.Space || base.IsInputKey(k); }
        protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode == Keys.Space && Enabled) { Checked = !Checked; e.Handled = true; } base.OnKeyDown(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF box = new RectangleF(0.5f, 1.5f, 18f, 18f);
            int a = Enabled ? 255 : 120;
            using (GraphicsPath p = Theme.Round(box, 6f))
            {
                if (isChecked)
                {
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(a, Theme.Accent))) g.FillPath(b, p);
                }
                else
                {
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(a, Theme.Field))) g.FillPath(b, p);
                    using (Pen pen = new Pen(Color.FromArgb(a, hover || Focused ? Theme.AccentBorder : Color.FromArgb(70, 80, 80)), 1f)) g.DrawPath(pen, p);
                }
            }
            if (isChecked)
            {
                using (Pen pen = new Pen(Color.FromArgb(a, 4, 28, 14), 2.2f))
                {
                    pen.StartCap = LineCap.Round; pen.EndCap = LineCap.Round; pen.LineJoin = LineJoin.Round;
                    g.DrawLines(pen, new PointF[] { new PointF(5.2f, 10.8f), new PointF(8.2f, 13.8f), new PointF(14.2f, 6.8f) });
                }
            }
            Rectangle tr = new Rectangle(28, 0, Width - 28, Height);
            TextRenderer.DrawText(g, Text, Font, tr, Enabled ? Theme.Text : Theme.Soft,
                TextFormatFlags.WordBreak | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
        }
    }

    // ------------------------------------------------------------------ list of chosen apps
    public class DarkList : Control
    {
        public NotifyCollection Items = new NotifyCollection();
        int sel = -1, hot = -1, scroll;
        const int RowH = 36;
        public string EmptyText = "Nothing here yet";
        public event EventHandler SelectedIndexChanged;
        public event EventHandler ItemActivated;

        public DarkList()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            TabStop = true;
            Font = Theme.Body(9.5f, false);
            Items.Changed += delegate
            {
                if (sel >= Items.Count) sel = -1;
                Invalidate();
            };
        }

        public int SelectedIndex
        {
            get { return sel; }
            set
            {
                int v = (value < 0 || value >= Items.Count) ? -1 : value;
                if (v == sel) return;
                sel = v; Invalidate();
                if (SelectedIndexChanged != null) SelectedIndexChanged(this, EventArgs.Empty);
            }
        }

        int Hit(int y)
        {
            int i = (y + scroll - 8) / RowH;
            if (y + scroll < 8) return -1;
            return (i >= 0 && i < Items.Count) ? i : -1;
        }
        protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnMouseMove(MouseEventArgs e) { int h = Hit(e.Y); if (h != hot) { hot = h; Invalidate(); } base.OnMouseMove(e); }
        protected override void OnMouseLeave(EventArgs e) { hot = -1; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { Focus(); int h = Hit(e.Y); if (h >= 0) SelectedIndex = h; base.OnMouseDown(e); }
        protected override void OnMouseDoubleClick(MouseEventArgs e)
        {
            int h = Hit(e.Y);
            if (h >= 0 && ItemActivated != null) ItemActivated(this, EventArgs.Empty);
            base.OnMouseDoubleClick(e);
        }
        protected override void OnMouseWheel(MouseEventArgs e)
        {
            int max = Math.Max(0, Items.Count * RowH + 16 - Height);
            scroll = Math.Max(0, Math.Min(max, scroll - Math.Sign(e.Delta) * RowH));
            Invalidate();
            base.OnMouseWheel(e);
        }
        protected override bool IsInputKey(Keys k) { return k == Keys.Up || k == Keys.Down || base.IsInputKey(k); }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode == Keys.Down) { SelectedIndex = Math.Min(Items.Count - 1, sel + 1); e.Handled = true; }
            else if (e.KeyCode == Keys.Up) { SelectedIndex = Math.Max(0, sel - 1); e.Handled = true; }
            base.OnKeyDown(e);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 12f))
            {
                using (SolidBrush b = new SolidBrush(Theme.Field)) g.FillPath(b, p);
                using (Pen pen = new Pen(Theme.FieldBorder)) g.DrawPath(pen, p);
            }
            if (Items.Count == 0)
            {
                TextRenderer.DrawText(g, EmptyText, Font, ClientRectangle, Theme.Muted,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.WordBreak | TextFormatFlags.NoPrefix);
                return;
            }
            Region old = g.Clip;
            g.SetClip(new RectangleF(1, 1, Width - 2, Height - 2));
            for (int i = 0; i < Items.Count; i++)
            {
                int y = 8 + i * RowH - scroll;
                if (y + RowH < 0 || y > Height) continue;
                RectangleF rr = new RectangleF(8.5f, y + 0.5f, Width - 17f, RowH - 4f);
                bool isSel = (i == sel), isHot = (i == hot) && Enabled;
                if (isSel || isHot)
                {
                    using (GraphicsPath rp = Theme.Round(rr, 9f))
                    {
                        using (SolidBrush b = new SolidBrush(isSel ? Theme.AccentFill : Color.FromArgb(14, 255, 255, 255))) g.FillPath(b, rp);
                        if (isSel) using (Pen pen = new Pen(Theme.AccentBorder)) g.DrawPath(pen, rp);
                    }
                }
                using (SolidBrush db = new SolidBrush(Enabled ? Theme.Accent : Theme.Muted))
                    g.FillEllipse(db, rr.X + 12f, rr.Y + rr.Height / 2f - 3.5f, 7f, 7f);
                Rectangle tr = new Rectangle((int)rr.X + 28, (int)rr.Y, (int)rr.Width - 36, (int)rr.Height);
                TextRenderer.DrawText(g, Items[i], Font, tr, Enabled ? Theme.Text : Theme.Soft,
                    TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
            }
            g.Clip = old;
        }
    }

    // ------------------------------------------------------------------ segmented control + tabs
    public class Segmented : Control
    {
        public NotifyCollection Items = new NotifyCollection();
        int idx = 0, hot = -1;
        public event EventHandler SelectedIndexChanged;

        public Segmented()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
            TabStop = true;
            Font = Theme.Body(9.75f, true);
            Items.Changed += delegate { Invalidate(); };
        }
        public int SelectedIndex
        {
            get { return idx; }
            set
            {
                int v = (value < 0 || value >= Items.Count) ? 0 : value;
                if (v == idx) return;
                idx = v; Invalidate();
                if (SelectedIndexChanged != null) SelectedIndexChanged(this, EventArgs.Empty);
            }
        }
        int HitIdx(int x)
        {
            if (Items.Count == 0) return -1;
            float w = (Width - 8f) / Items.Count;
            int i = (int)((x - 4f) / w);
            return (i >= 0 && i < Items.Count) ? i : -1;
        }
        protected override void OnEnabledChanged(EventArgs e) { hot = -1; Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnMouseMove(MouseEventArgs e) { int h = HitIdx(e.X); if (h != hot) { hot = h; Invalidate(); } base.OnMouseMove(e); }
        protected override void OnMouseLeave(EventArgs e) { hot = -1; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseClick(MouseEventArgs e) { base.OnMouseClick(e); int h = HitIdx(e.X); if (h >= 0 && Enabled) { Focus(); SelectedIndex = h; } }
        protected override bool IsInputKey(Keys k) { return k == Keys.Left || k == Keys.Right || base.IsInputKey(k); }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (!Enabled) return;
            if (e.KeyCode == Keys.Left) { SelectedIndex = Math.Max(0, idx - 1); e.Handled = true; }
            else if (e.KeyCode == Keys.Right) { SelectedIndex = Math.Min(Items.Count - 1, idx + 1); e.Handled = true; }
            base.OnKeyDown(e);
        }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 14f))
            {
                using (SolidBrush b = new SolidBrush(Color.FromArgb(Enabled ? 238 : 160, Theme.Card))) g.FillPath(b, p);
                using (Pen pen = new Pen(Theme.CardBorder)) g.DrawPath(pen, p);
            }
            if (Items.Count == 0) return;
            float w = (Width - 8f) / Items.Count;
            for (int i = 0; i < Items.Count; i++)
            {
                RectangleF sr = new RectangleF(4f + i * w + 0.5f, 4.5f, w - 1f, Height - 9f);
                bool on = (i == idx);
                if (on)
                {
                    using (GraphicsPath sp = Theme.Round(sr, 10f))
                    {
                        using (LinearGradientBrush lb = new LinearGradientBrush(sr, Color.FromArgb(Enabled ? 255 : 150, 30, 58, 45), Color.FromArgb(Enabled ? 255 : 150, 22, 44, 34), 90f)) g.FillPath(lb, sp);
                        using (Pen pen = new Pen(Color.FromArgb(Enabled ? 255 : 130, Theme.AccentBorder))) g.DrawPath(pen, sp);
                    }
                }
                else if (i == hot && Enabled)
                {
                    using (GraphicsPath sp = Theme.Round(sr, 10f))
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(12, 255, 255, 255))) g.FillPath(b, sp);
                }
                Color tc = on ? (Enabled ? Theme.Text : Theme.Soft) : (Enabled ? Theme.Soft : Theme.Muted);
                TextRenderer.DrawText(g, Items[i], Font, Rectangle.Round(sr), tc,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
            }
        }
    }

    public class TabStrip : Control
    {
        public NotifyCollection Items = new NotifyCollection();
        int idx = 0, hot = -1;
        public event EventHandler SelectedIndexChanged;

        public TabStrip()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            Cursor = Cursors.Hand;
            TabStop = true;
            Font = Theme.Body(10f, true);
            Items.Changed += delegate { Invalidate(); };
        }
        public int SelectedIndex
        {
            get { return idx; }
            set
            {
                int v = (value < 0 || value >= Items.Count) ? 0 : value;
                if (v == idx) return;
                idx = v; Invalidate();
                if (SelectedIndexChanged != null) SelectedIndexChanged(this, EventArgs.Empty);
            }
        }
        int TabWidth(Graphics g, int i)
        {
            return TextRenderer.MeasureText(g, Items[i], Font, new Size(1000, 100), TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix).Width + 28;
        }
        int HitIdx(int x)
        {
            using (Graphics g = CreateGraphics())
            {
                int left = 0;
                for (int i = 0; i < Items.Count; i++)
                {
                    int w = TabWidth(g, i);
                    if (x >= left && x < left + w) return i;
                    left += w;
                }
            }
            return -1;
        }
        protected override void OnMouseMove(MouseEventArgs e) { int h = HitIdx(e.X); if (h != hot) { hot = h; Invalidate(); } base.OnMouseMove(e); }
        protected override void OnMouseLeave(EventArgs e) { hot = -1; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseClick(MouseEventArgs e) { base.OnMouseClick(e); int h = HitIdx(e.X); if (h >= 0) { Focus(); SelectedIndex = h; } }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (Pen line = new Pen(Color.FromArgb(34, 255, 255, 255)))
                g.DrawLine(line, 0, Height - 1, Width, Height - 1);
            int left = 0;
            for (int i = 0; i < Items.Count; i++)
            {
                int w = TabWidth(g, i);
                bool on = (i == idx);
                Color tc = on ? Theme.AccentHi : (i == hot ? Theme.Text : Theme.Soft);
                TextRenderer.DrawText(g, Items[i], Font, new Rectangle(left, 0, w, Height - 3), tc,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
                if (on)
                    using (SolidBrush b = new SolidBrush(Theme.Accent))
                        g.FillRectangle(b, left + 14, Height - 3, w - 28, 3);
                left += w;
            }
        }
    }

    // ------------------------------------------------------------------ hover tooltip bubble ("?")
    public class HelpDot : Control
    {
        bool hover;
        public string Tip = "";
        ToolTip tt;
        public HelpDot()
        {
            Size = new Size(18, 18);
            Cursor = Cursors.Help;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            tt = new ToolTip();
            tt.InitialDelay = 250; tt.ReshowDelay = 100; tt.AutoPopDelay = 12000;
            tt.BackColor = Color.FromArgb(18, 22, 23);
            tt.ForeColor = Theme.Text;
        }
        protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); tt.SetToolTip(this, Tip); }
        public void SetTip(string s) { Tip = s; tt.SetToolTip(this, s); }
        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, 16f, 16f);
            using (Pen p = new Pen(hover ? Theme.AccentHi : Theme.Muted, 1.2f)) g.DrawEllipse(p, r);
            using (Font f = Theme.Body(7.5f, true))
                TextRenderer.DrawText(g, "?", f, new Rectangle(0, 0, 17, 17), hover ? Theme.AccentHi : Theme.Muted,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
        }
    }

    // ------------------------------------------------------------------ small rounded tag ("Tunnelled")
    public class Tag : Control
    {
        public Tag()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            Font = Theme.Body(7.75f, true);
            Size = new Size(72, 18);
        }
        public override string Text { get { return base.Text; } set { base.Text = value; Invalidate(); } }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, Height / 2f))
            {
                using (SolidBrush b = new SolidBrush(Color.FromArgb(60, 16, 90, 60))) g.FillPath(b, p);
                using (Pen pen = new Pen(Color.FromArgb(70, Theme.Accent))) g.DrawPath(pen, p);
            }
            TextRenderer.DrawText(g, Text, Font, ClientRectangle, Theme.AccentHi,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
        }
    }

    // ------------------------------------------------------------------ icon box: shows a real extracted file icon, falls back to a glyph
    public class IconBox : Control
    {
        Icon icon;
        public IconBox()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            Size = new Size(30, 30);
        }
        public void LoadFrom(string exePath)
        {
            if (icon != null) { icon.Dispose(); icon = null; }
            try { if (!string.IsNullOrEmpty(exePath) && System.IO.File.Exists(exePath)) icon = Icon.ExtractAssociatedIcon(exePath); }
            catch { icon = null; }
            Invalidate();
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 8f))
            {
                using (SolidBrush b = new SolidBrush(Theme.Tile)) g.FillPath(b, p);
                using (Pen pen = new Pen(Theme.TileBorder)) g.DrawPath(pen, p);
            }
            if (icon != null)
            {
                g.DrawIcon(icon, new Rectangle(5, 5, Width - 10, Height - 10));
            }
            else
            {
                float cx = Width / 2f, cy = Height / 2f;
                using (SolidBrush b = new SolidBrush(Theme.Soft))
                    g.FillEllipse(b, cx - 3f, cy - 3f, 6f, 6f);
            }
        }
        protected override void Dispose(bool d) { if (d && icon != null) icon.Dispose(); base.Dispose(d); }
    }

    public class AppRow
    {
        public string Path, Label, Name;
        public object Aumid;
    }

    // ------------------------------------------------------------------ tunnelled-app row list with icons, tags and a trash button
    public class AppListView : Control
    {
        public List<AppRow> Rows = new List<AppRow>();
        int sel = -1, hot = -1, hotTrash = -1, scroll;
        const int RowH = 58;
        public event EventHandler SelectedIndexChanged;
        public event EventHandler<int> RemoveRequested;
        public event EventHandler<string[]> FilesDropped;

        public AppListView()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor | ControlStyles.Selectable, true);
            BackColor = Color.Transparent;
            TabStop = true;
            Font = Theme.Body(9.5f, true);
            AllowDrop = true;
        }
        public int SelectedIndex
        {
            get { return sel; }
            set { int v = (value < 0 || value >= Rows.Count) ? -1 : value; if (v == sel) return; sel = v; Invalidate(); if (SelectedIndexChanged != null) SelectedIndexChanged(this, EventArgs.Empty); }
        }
        public void Refresh2() { if (sel >= Rows.Count) sel = -1; Invalidate(); }

        Rectangle TrashRect(int i)
        {
            int y = 8 + i * RowH - scroll;
            return new Rectangle(Width - 44, y + RowH / 2 - 13, 26, 26);
        }
        int Hit(int y)
        {
            if (y + scroll < 8) return -1;
            int i = (y + scroll - 8) / RowH;
            return (i >= 0 && i < Rows.Count) ? i : -1;
        }
        protected override void OnDragEnter(DragEventArgs e)
        {
            if (Enabled && e.Data.GetDataPresent(DataFormats.FileDrop)) e.Effect = DragDropEffects.Copy; else e.Effect = DragDropEffects.None;
        }
        protected override void OnDragDrop(DragEventArgs e)
        {
            if (!Enabled) return;
            string[] files = (string[])e.Data.GetData(DataFormats.FileDrop);
            List<string> exes = new List<string>();
            foreach (string f in files) if (f.ToLowerInvariant().EndsWith(".exe")) exes.Add(f);
            if (exes.Count > 0 && FilesDropped != null) FilesDropped(this, exes.ToArray());
        }
        protected override void OnEnabledChanged(EventArgs e) { hot = -1; hotTrash = -1; Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnMouseMove(MouseEventArgs e)
        {
            int h = Hit(e.Y);
            int ht = -1;
            if (h >= 0 && TrashRect(h).Contains(e.Location)) ht = h;
            if (h != hot || ht != hotTrash) { hot = h; hotTrash = ht; Cursor = ht >= 0 ? Cursors.Hand : Cursors.Default; Invalidate(); }
            base.OnMouseMove(e);
        }
        protected override void OnMouseLeave(EventArgs e) { hot = -1; hotTrash = -1; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e)
        {
            Focus();
            int h = Hit(e.Y);
            if (h >= 0 && TrashRect(h).Contains(e.Location)) { if (RemoveRequested != null) RemoveRequested(this, h); }
            else if (h >= 0) SelectedIndex = h;
            base.OnMouseDown(e);
        }
        protected override void OnMouseWheel(MouseEventArgs e)
        {
            int max = Math.Max(0, Rows.Count * RowH + 16 - Height);
            scroll = Math.Max(0, Math.Min(max, scroll - Math.Sign(e.Delta) * RowH));
            Invalidate(); base.OnMouseWheel(e);
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            RectangleF r = new RectangleF(0.5f, 0.5f, Width - 1f, Height - 1f);
            using (GraphicsPath p = Theme.Round(r, 14f))
            {
                using (SolidBrush b = new SolidBrush(Theme.Field)) g.FillPath(b, p);
                using (Pen pen = new Pen(Theme.FieldBorder, 1f) { DashStyle = Rows.Count == 0 ? DashStyle.Dash : DashStyle.Solid }) g.DrawPath(pen, p);
            }
            if (Rows.Count == 0)
            {
                TextRenderer.DrawText(g, "Drag and drop .exe files here, or use Add / Browse above", Theme.Body(9f, false), ClientRectangle, Theme.Muted,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.WordBreak | TextFormatFlags.NoPrefix);
                return;
            }
            Region old = g.Clip;
            g.SetClip(new RectangleF(1, 1, Width - 2, Height - 2));
            for (int i = 0; i < Rows.Count; i++)
            {
                int y = 8 + i * RowH - scroll;
                if (y + RowH < 0 || y > Height) continue;
                RectangleF rr = new RectangleF(6.5f, y + 2f, Width - 13f, RowH - 8f);
                bool isSel = (i == sel), isHot = (i == hot) && Enabled;
                if (isSel || isHot)
                {
                    using (GraphicsPath rp = Theme.Round(rr, 10f))
                    {
                        using (SolidBrush b = new SolidBrush(isSel ? Theme.AccentFill : Color.FromArgb(14, 255, 255, 255))) g.FillPath(b, rp);
                        if (isSel) using (Pen pen = new Pen(Theme.AccentBorder)) g.DrawPath(pen, rp);
                    }
                }
                AppRow row = Rows[i];
                RectangleF ic = new RectangleF(rr.X + 10f, rr.Y + (rr.Height - 30f) / 2f, 30f, 30f);
                using (GraphicsPath ip = Theme.Round(ic, 8f))
                {
                    using (SolidBrush b = new SolidBrush(Theme.Tile)) g.FillPath(b, ip);
                    using (Pen pen = new Pen(Theme.TileBorder)) g.DrawPath(pen, ip);
                }
                try
                {
                    if (!string.IsNullOrEmpty(row.Path) && System.IO.File.Exists(row.Path))
                        using (Icon ico = Icon.ExtractAssociatedIcon(row.Path))
                            if (ico != null) g.DrawIcon(ico, Rectangle.Round(RectangleF.Inflate(ic, -5f, -5f)));
                }
                catch { }
                string name = row.Label + " (" + row.Name + ")";
                int ix = (int)(ic.Right + 12f);
                TextRenderer.DrawText(g, name, Theme.Body(9.5f, true), new Rectangle(ix, (int)rr.Y + 6, (int)rr.Width - 110, 20), Enabled ? Theme.Text : Theme.Soft,
                    TextFormatFlags.EndEllipsis | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
                Rectangle tagR = new Rectangle(ix, (int)rr.Bottom - 22, 72, 17);
                using (GraphicsPath tp = Theme.Round(tagR, 8.5f))
                {
                    using (SolidBrush b = new SolidBrush(Color.FromArgb(60, 16, 90, 60))) g.FillPath(b, tp);
                    using (Pen pen = new Pen(Color.FromArgb(70, Theme.Accent))) g.DrawPath(pen, tp);
                }
                TextRenderer.DrawText(g, "Tunnelled", Theme.Body(7f, true), tagR, Theme.AccentHi,
                    TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
                Rectangle trash = TrashRect(i);
                bool th = (i == hotTrash);
                using (GraphicsPath tp = Theme.Round(trash, 8f))
                    if (th) using (SolidBrush b = new SolidBrush(Color.FromArgb(40, 239, 68, 68))) g.FillPath(b, tp);
                DrawTrash(g, trash, th ? Theme.Danger : Theme.Muted);
            }
            g.Clip = old;
        }
        void DrawTrash(Graphics g, Rectangle r, Color c)
        {
            using (Pen p = new Pen(c, 1.6f))
            {
                p.StartCap = LineCap.Round; p.EndCap = LineCap.Round;
                int x = r.X + 7, y = r.Y + 7, w = r.Width - 14, h = r.Height - 11;
                g.DrawLine(p, x, y + 2, x + w, y + 2);
                g.DrawLine(p, x + 3, y + 2, x + 3, y + h + 2); g.DrawLine(p, x + w - 3, y + 2, x + w - 3, y + h + 2);
                g.DrawLine(p, x + 3, y + h + 2, x + w - 3, y + h + 2);
                g.DrawLine(p, x + w / 2 - 4, y, x + w / 2 + 4, y);
            }
        }
    }

    // ------------------------------------------------------------------ bottom status bar
    public class StatusBar : Control
    {
        public StatusBar()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
            Font = Theme.Body(8.5f, false);
        }
        public Dot StatusDot;
        public SpacedLabel LblLeft, LblRight;
        public void Build()
        {
            StatusDot = new Dot(); StatusDot.SetBounds(16, (Height - 10) / 2, 10, 10); Controls.Add(StatusDot);
            LblLeft = new SpacedLabel(); LblLeft.Font = Font; LblLeft.ForeColor = Theme.Soft;
            LblLeft.SetBounds(34, 0, 500, Height); Controls.Add(LblLeft);
            LblRight = new SpacedLabel(); LblRight.Font = Font; LblRight.ForeColor = Theme.Muted; LblRight.Align = StringAlignment.Far;
            Controls.Add(LblRight);
        }
        protected override void OnResize(EventArgs e)
        {
            base.OnResize(e);
            if (LblRight != null) LblRight.SetBounds(Width - 320, 0, 300, Height);
            if (StatusDot != null) StatusDot.Top = (Height - 10) / 2;
            if (LblLeft != null) LblLeft.Top = 0; 
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            using (SolidBrush b = new SolidBrush(Color.FromArgb(235, 17, 22, 23))) g.FillRectangle(b, ClientRectangle);
            using (Pen p = new Pen(Color.FromArgb(28, 255, 255, 255))) g.DrawLine(p, 0, 0, Width, 0);
        }
    }

    // ------------------------------------------------------------------ the main window layout (single screen, matches the reference design)
    public class MainWindow : TunnelForm
    {
        public PillButton BtnToggle;
        public SpacedLabel LblStatus, LblSub, LblAdmin, LblVersion, LblChips;
        public Dot StatusDot;
        public Card StatusCard;
        public Segmented ModeSeg;
        public DarkSelect ToolSelect, AppPick;
        public DarkCheck ChkAuto, ChkRestart;
        public Card AppsCard;
        public PillButton BtnAdd, BtnBrowse, BtnRemove;
        public AppListView ListApps;
        public DarkInput TxtCmd, TxtProxy;
        public StatusBar Bar;
        public HelpDot HelpWhat, HelpTool, HelpCmd, HelpApps;
        public Shield ShieldDot;
        public Tag StateTag;

        bool locked, appsAvail;

        static SpacedLabel Lbl(Control parent, string text, int x, int y, int w, int h, Font f, Color c)
        {
            SpacedLabel l = new SpacedLabel();
            l.Text = text; l.Font = f; l.ForeColor = c;
            l.SetBounds(x, y, w, h);
            parent.Controls.Add(l);
            return l;
        }
        static SpacedLabel MonoLbl(Control parent, string text, int x, int y, int w)
        {
            SpacedLabel l = Lbl(parent, text, x, y, w, 15, Theme.Body(8.5f, false), Theme.Soft);
            return l;
        }
        static T Place<T>(Control parent, T c, int x, int y, int w, int h) where T : Control
        {
            c.SetBounds(x, y, w, h);
            parent.Controls.Add(c);
            return c;
        }
        static HelpDot Help(Control parent, int x, int y, string tip)
        {
            HelpDot h = Place(parent, new HelpDot(), x, y, 18, 18);
            h.SetTip(tip);
            return h;
        }

        public MainWindow()
        {
            Theme.InitFonts();
            Text = "Network Tunnel";
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = new Size(1180, 760);
            Font = Theme.Body(9f, false);

            int padTop = 26;
            int leftX = 32, leftW = 540;
            int rightX = 600, rightW = 548;

            // ---- status card (left)
            StatusCard = Place(this, new Card(), leftX, padTop, leftW, 300);
            StatusCard.TopGlow = true;
            StatusDot = Place(StatusCard, new Dot(), 32, 34, 20, 20);
            LblStatus = Lbl(StatusCard, "Disconnected", 62, 24, 320, 36, Theme.Head(21f, true), Theme.Text);
            LblStatus.Tracking = -0.3f;
            LblSub = Lbl(StatusCard, "Normal internet, no tunnel", 28, 188, leftW - 56, 22, Theme.Body(10f, false), Theme.Soft);
            LblSub.Ellipsis = true; LblSub.Align = StringAlignment.Center;
            ShieldDot = Place(StatusCard, new Shield(), leftW - 104, 18, 76, 76);
            StateTag = Place(StatusCard, new Tag(), 62, 63, 170, 22);
            Card line = Place(StatusCard, new Card(), 28, 100, leftW - 56, 1); line.Radius = 0;

            BtnToggle = Place(StatusCard, new PillButton(), 28, 116, leftW - 56, 58);
            BtnToggle.GlowPad = 9;
            BtnToggle.Radius = 14;
            BtnToggle.Font = Theme.Head(12.5f, true);
            BtnToggle.Style = PillStyle.Primary;
            BtnToggle.Text = "TURN ON";

            LblChips = Lbl(StatusCard, "", 28, 278, leftW - 56, 20, Theme.Body(9.5f, false), Theme.Soft);
            LblChips.Align = StringAlignment.Center;
            LblChips.Ellipsis = true;

            Panel chipRow = new Panel(); chipRow.BackColor = Color.Transparent;
            chipRow.SetBounds(28, 222, leftW - 56, 30);
            StatusCard.Controls.Add(chipRow);
            Card chip1 = Place(chipRow, new Card(), 0, 0, 1, 28); chip1.Radius = 14; chip1.Fill = Theme.Tile; chip1.Border = Theme.TileBorder; chip1.FillAlpha = 255;
            SpacedLabel chip1L = Lbl(chip1, "", 14, 0, 1, 28, Theme.Mono(8f), Theme.Soft); chip1L.Tracking = 0.4f;
            Card chip2 = Place(chipRow, new Card(), 0, 0, 1, 28); chip2.Radius = 14; chip2.Fill = Theme.Tile; chip2.Border = Theme.TileBorder; chip2.FillAlpha = 255;
            SpacedLabel chip2L = Lbl(chip2, "", 14, 0, 1, 28, Theme.Mono(8f), Theme.Soft); chip2L.Tracking = 0.4f;
            ChipProxy = chip1; ChipProxyLbl = chip1L; ChipTool = chip2; ChipToolLbl = chip2L;

            LblAdmin = Lbl(StatusCard, "", 28, 256, leftW - 56, 16, Theme.Body(8.5f, false), Theme.Amber);
            LblAdmin.Align = StringAlignment.Center;

            // ---- settings (left, below the card)
            int sy = padTop + 300 + 30;
            int colW = (leftW - 18) / 2;
            MonoLbl(this, "WHAT TO TUNNEL", leftX, sy, 240);
            Help(this, leftX + colW - 20, sy - 2, "Whole PC sends every app through the tool.\nChosen apps only tunnels the apps you pick below.");
            MonoLbl(this, "TUNNELING TOOL", leftX + colW + 18, sy, 240);
            Help(this, leftX + colW + 18 + colW - 20, sy - 2, "The bypass tool that does the actual work.\nGreenTunnel and similar run a local proxy;\nGoodbyeDPI works on the whole PC with no proxy.");
            ModeSeg = Place(this, new Segmented(), leftX, sy + 20, colW, 42);
            ModeSeg.Items.Add("Whole PC");
            ModeSeg.Items.Add("Chosen apps");
            ToolSelect = Place(this, new DarkSelect(), leftX + colW + 18, sy + 20, colW, 42);

            sy += 20 + 42 + 22;
            MonoLbl(this, "START COMMAND", leftX, sy, 240);
            Help(this, leftX + colW - 20, sy - 2, "The command that starts the tool.\nLeave empty if you start it yourself.");
            MonoLbl(this, "PROXY ADDRESS", leftX + colW + 18, sy, 240);
            Help(this, leftX + colW + 18 + colW - 20, sy - 2, "Local address of the tool's proxy, host:port.\nLeave empty for tools that need no proxy.");
            TxtCmd = Place(this, new DarkInput(), leftX, sy + 20, colW, 38);
            TxtProxy = Place(this, new DarkInput(), leftX + colW + 18, sy + 20, colW, 38);

            sy += 20 + 38 + 22;
            ChkAuto = Place(this, new DarkCheck(), leftX, sy, leftW, 22);
            ChkAuto.Text = "Turn on automatically when I sign in to Windows";

            sy += 30;
            Lbl(this, "Minimize sends it to the tray (arrow near the clock). Right-click the tray icon to turn it on or off. Closing the window turns everything off.",
                leftX + 2, sy, leftW - 4, 40, Theme.Body(8.5f, false), Theme.Muted).Wrap = true;

            // ---- apps card (right)
            AppsCard = Place(this, new Card(), rightX, padTop, rightW, 760 - padTop - 56);
            SpacedLabel appsTitle = Lbl(AppsCard, "APPS TO TUNNEL", 24, 20, 300, 20, Theme.Body(11f, true), Theme.Text);
            appsTitle.Tracking = 0.6f;
            HelpApps = Help(AppsCard, 24 + 158, 21, "Apps you add here always use the tunnel while it is ON.\nThey restart once when you add them or turn the tunnel on,\nand reopening them later also goes through the tunnel.\nWorks with Chromium/Electron apps (Chrome, Edge, Brave,\nDiscord, VS Code...). Firefox needs 'Whole PC'.");

            MonoLbl(AppsCard, "RUNNING APPS", 24, 58, 300);
            AppPick = Place(AppsCard, new DarkSelect(), 24, 76, rightW - 48, 40);
            AppPick.Placeholder = "Choose open app... (or search)";
            AppPick.EmptyText = "No open apps found. Open the app first.";

            BtnAdd = Place(AppsCard, new PillButton(), 24, 126, (rightW - 48 - 12) * 48 / 100, 36);
            BtnAdd.Style = PillStyle.Accent; BtnAdd.Text = "+  Add Selected App";
            BtnBrowse = Place(AppsCard, new PillButton(), 24 + (rightW - 48 - 12) * 48 / 100 + 12, 126, (rightW - 48 - 12) * 52 / 100, 36);
            BtnBrowse.Style = PillStyle.Ghost; BtnBrowse.Text = "Browse for .exe...";

            MonoLbl(AppsCard, "TUNNELLED APPS", 24, 180, 300);
            ListApps = Place(AppsCard, new AppListView(), 24, 198, rightW - 48, 340);
            BtnRemove = Place(AppsCard, new PillButton(), 24, 546, rightW - 48, 34);
            BtnRemove.Style = PillStyle.Ghost; BtnRemove.Text = "Remove Selected";
            ChkRestart = Place(AppsCard, new DarkCheck(), 24, 592, rightW - 48, 22);
            ChkRestart.Text = "Also restart apps that are already open";
            Help(AppsCard, 24 + 296, 591, "Unticked: an app already open when you turn the\ntunnel on is left alone, and gets tunnelled the next\ntime you close and reopen it.");

            // ---- bottom status bar
            Bar = new StatusBar();
            Bar.SetBounds(0, 760 - 36, 1180, 36);
            Controls.Add(Bar);
            Bar.Build();
            LblVersion = Bar.LblRight;

            ModeSeg.SelectedIndexChanged += delegate { UpdateAppsSection(); };

            SetPowerState(false);
        }

        public Card ChipProxy, ChipTool;
        public SpacedLabel ChipProxyLbl, ChipToolLbl;

        void SizeChip(Card chip, SpacedLabel lbl, int x)
        {
            using (Graphics g = CreateGraphics())
            {
                int tw = TextRenderer.MeasureText(g, lbl.Text, lbl.Font, new Size(600, 30), TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix).Width;
                int w = tw + 28;
                chip.SetBounds(x, 0, w, 28);
                lbl.SetBounds(14, 0, w - 14, 28);
            }
        }

        public void SetChips(string proxyText, string toolText)
        {
            ChipProxyLbl.Text = proxyText;
            ChipToolLbl.Text = toolText;
            SizeChip(ChipProxy, ChipProxyLbl, 0);
            SizeChip(ChipTool, ChipToolLbl, ChipProxy.Width + 10);
            Control row = ChipProxy.Parent;
            int left = Math.Max(0, (row.Width - ChipProxy.Width - 10 - ChipTool.Width) / 2);
            ChipProxy.Left = left; ChipTool.Left = left + ChipProxy.Width + 10;
        }

        public void UpdateAppsSection()
        {
            bool appsMode = (ModeSeg.SelectedIndex == 1);
            AppsCard.Accent = appsMode;
            AppsCard.Visible = appsMode;
            ClientSize = new Size(appsMode ? 1180 : 604, 760);
            Bar.Width = ClientSize.Width;
            Bar.LblRight.Visible = appsMode;
            foreach (Control c in AppsCard.Controls)
            {
                if (c is SpacedLabel || c is HelpDot) continue;
                c.Enabled = appsMode && !locked;
            }
            if (!appsMode)
            {
                foreach (Control c in AppsCard.Controls) if (!(c is SpacedLabel) && !(c is HelpDot)) c.Enabled = false;
            }
        }

        public void SetPowerState(bool on)
        {
            if (on)
            {
                BtnToggle.Style = PillStyle.Danger; BtnToggle.Text = "DISCONNECT";
                BtnToggle.GlowPad = 0;
                StatusDot.State = 2; ShieldDot.On = true; StateTag.Text = "Tunnel active";
                StatusCard.Accent = true;
                LblSub.ForeColor = Theme.Soft;
                GlowLevel = 1.0f;
            }
            else
            {
                BtnToggle.Style = PillStyle.Primary; BtnToggle.Text = "TURN ON";
                BtnToggle.GlowPad = 9;
                StatusDot.State = 0; ShieldDot.On = false; StateTag.Text = "Not connected";
                StatusCard.Accent = false;
                LblSub.ForeColor = Theme.Soft;
                GlowLevel = 0.45f;
            }
            BtnToggle.Invalidate();
        }

        public void SetBusy()
        {
            StatusDot.State = 1;
            LblSub.ForeColor = Theme.Amber;
        }

        public void SetLocked(bool v) { locked = v; ApplyEnabled(); }
        public void SetAppsAvailable(bool v) { appsAvail = v; ApplyEnabled(); }

        void ApplyEnabled()
        {
            ModeSeg.Enabled = !locked;
            ToolSelect.Enabled = !locked;
            TxtCmd.Locked = locked;
            TxtProxy.Locked = locked;
            UpdateAppsSection();
        }
    }

    // ------------------------------------------------------------------ dark message box
    public static class DarkDialog
    {
        // buttons: "OK" or "YesNo". Returns "OK", "Yes" or "No".
        public static string Show(string text, string title, string buttons)
        {
            Theme.InitFonts();
            string result = buttons == "YesNo" ? "No" : "OK";
            using (TunnelForm f = new TunnelForm())
            {
                f.SetGlowNow(0.55f);
                f.Text = title;
                f.FormBorderStyle = FormBorderStyle.FixedDialog;
                f.MaximizeBox = false; f.MinimizeBox = false;
                f.ShowInTaskbar = false;
                f.StartPosition = FormStartPosition.CenterScreen;
                f.TopMost = true;
                int w = 440;
                Font font = Theme.Body(10f, false);
                Size sz;
                using (Bitmap bm = new Bitmap(1, 1))
                using (Graphics g = Graphics.FromImage(bm))
                    sz = TextRenderer.MeasureText(g, text, font, new Size(w - 64, 2000), TextFormatFlags.WordBreak | TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix);
                int h = Math.Min(sz.Height, 420);
                f.ClientSize = new Size(w, 32 + h + 28 + 44 + 28);

                SpacedLabel l = new SpacedLabel();
                l.Text = text; l.Font = font; l.ForeColor = Theme.Text; l.Wrap = true;
                l.SetBounds(32, 32, w - 64, h + 4);
                f.Controls.Add(l);

                string res = result;
                PillButton ok = new PillButton();
                ok.Style = PillStyle.Primary;
                ok.Font = Theme.Head(10f, true);
                PillButton no = null;
                if (buttons == "YesNo")
                {
                    ok.Text = "Yes";
                    no = new PillButton(); no.Style = PillStyle.Ghost; no.Text = "No";
                    no.SetBounds(w - 32 - 100 - 8 - 100, 32 + h + 28, 100, 40);
                    ok.SetBounds(w - 32 - 100, 32 + h + 28, 100, 40);
                    no.Click += delegate { res = "No"; f.Close(); };
                    f.Controls.Add(no);
                }
                else
                {
                    ok.Text = "OK";
                    ok.SetBounds(w - 32 - 100, 32 + h + 28, 100, 40);
                }
                ok.Click += delegate { res = (buttons == "YesNo") ? "Yes" : "OK"; f.Close(); };
                f.Controls.Add(ok);
                f.ShowDialog();
                return res;
            }
        }
    }
}

// ---------------------------------------------------------------- Windows helpers called from PowerShell
public static class WinInet
{
    [DllImport("wininet.dll", SetLastError = true)]
    public static extern bool InternetSetOption(IntPtr hInternet, int option, IntPtr buffer, int length);

    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr handle);
}

// Starts Microsoft Store (packaged) apps with command line arguments
[ComImport, Guid("2e941141-7f97-4756-ba1d-9decde894a3d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IApplicationActivationManager
{
    [PreserveSig]
    int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
                            [MarshalAs(UnmanagedType.LPWStr)] string arguments,
                            int options, out uint processId);
}

[ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")]
class ApplicationActivationManager { }

public static class AppActivator
{
    public static uint Activate(string aumid, string arguments)
    {
        IApplicationActivationManager m = (IApplicationActivationManager)new ApplicationActivationManager();
        uint pid;
        Marshal.ThrowExceptionForHR(m.ActivateApplication(aumid, arguments, 0, out pid));
        return pid;
    }
}

"@
Add-Type -TypeDefinition $TunnelUiSource -ReferencedAssemblies System.Windows.Forms, System.Drawing, System.Core -Language CSharp -WarningAction SilentlyContinue


# Are we running as a compiled .exe or as a .ps1 script?
$script:IsExe = $false
$SelfPath = $PSCommandPath
try {
    $mm = [System.Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $mn = [System.IO.Path]::GetFileName($mm)
    if ($mn -ine 'powershell.exe' -and $mn -ine 'pwsh.exe' -and $mn -ine 'powershell_ise.exe') {
        $script:IsExe = $true
        $SelfPath = $mm
    }
} catch {}
if (-not $SelfPath) { $SelfPath = $MyInvocation.MyCommand.Path }
$SelfDir = Split-Path -Parent $SelfPath
if (-not $AutoOn) {
    try { if ([Environment]::GetCommandLineArgs() -contains '-AutoOn') { $AutoOn = $true } } catch {}
}
if (-not $Tray) {
    try { if ([Environment]::GetCommandLineArgs() -contains '-Tray') { $Tray = $true } } catch {}
}

$RegPath      = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
$StartupLnk   = Join-Path ([Environment]::GetFolderPath("Startup")) "Network Tunnel.lnk"
$SettingsDir  = Join-Path $env:APPDATA "NetworkTunnel"
$SettingsFile = Join-Path $SettingsDir "settings.json"
$ToolLog      = Join-Path $SettingsDir "tool.log"

[System.Windows.Forms.Application]::SetUnhandledExceptionMode([System.Windows.Forms.UnhandledExceptionMode]::CatchException)
[System.Windows.Forms.Application]::add_ThreadException({ param($s2, $e2) Write-Log $e2.Exception.ToString() })

$script:TunnelProc = $null
$script:IsOn = $false
$script:Prev = $null
$script:TunnelPort = $null
$script:Mode = 'whole'
$script:ProxyFlag = ''
$script:Busy = $false
$script:Apps = New-Object System.Collections.ArrayList
$script:Running = @()
$script:Restarts = New-Object System.Collections.ArrayList
$script:Ignore = @{}
$script:WaitNote = ''
$script:ToolProxy = ''
$script:ToolDown = 0
$LoopFlagRx    = '--proxy-server=(?:http|socks5)://(?:127\.0\.0\.1|localhost):(\d+)'
$LoopFlagStrip = '\s*--proxy-server=(?:http|socks5)://(?:127\.0\.0\.1|localhost):\d+'

# Cmd   = command that starts the tool (empty = you start it yourself)
# Proxy = local proxy address (empty = tool works at packet level, no proxy needed)
# Admin = needs administrator rights
$presets = [ordered]@{
    "GreenTunnel (proxy)"             = @{ Cmd = "green-tunnel";      Proxy = "127.0.0.1:8000";        Admin = $false }
    "SpoofDPI (proxy)"                = @{ Cmd = "spoofdpi";          Proxy = "127.0.0.1:8080";        Admin = $false }
    "ByeDPI (SOCKS proxy)"            = @{ Cmd = "ciadpi.exe";        Proxy = "socks=127.0.0.1:1080";  Admin = $false }
    "GoodbyeDPI (whole PC, no proxy)" = @{ Cmd = "goodbyedpi.exe -5"; Proxy = "";                      Admin = $true }
    "Other proxy tool (I start it)"   = @{ Cmd = "";                  Proxy = "127.0.0.1:8085";        Admin = $false }
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Refresh-Proxy {
    [WinInet]::InternetSetOption([IntPtr]::Zero, 39, [IntPtr]::Zero, 0) | Out-Null
    [WinInet]::InternetSetOption([IntPtr]::Zero, 37, [IntPtr]::Zero, 0) | Out-Null
}

function Wait-Port([int]$port, [int]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        try {
            $c = New-Object Net.Sockets.TcpClient
            $c.Connect("127.0.0.1", $port)
            $c.Close()
            return $true
        } catch {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 400
        }
    }
    return $false
}

function Test-Port([int]$port) {
    try {
        $c = New-Object Net.Sockets.TcpClient
        $iar = $c.BeginConnect("127.0.0.1", $port, $null, $null)
        $ok = $iar.AsyncWaitHandle.WaitOne(500) -and $c.Connected
        $c.Close()
        return $ok
    } catch { return $false }
}

# True when the proxy points only at this PC and nothing is listening there (a dead proxy = no internet)
function Test-DeadLoopbackProxy($server) {
    if (-not $server) { return $false }
    $ms = [regex]::Matches([string]$server, '(?:127\.0\.0\.1|localhost):(\d+)')
    if ($ms.Count -eq 0) { return $false }
    foreach ($m in $ms) { if (Test-Port ([int]$m.Groups[1].Value)) { return $false } }
    return $true
}

function Disable-Proxy {
    try {
        Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value 0 -Type DWord
        Remove-ItemProperty -Path $RegPath -Name ProxyServer -ErrorAction SilentlyContinue
    } catch {}
    Refresh-Proxy
}

# Safety net: clean up a leftover dead proxy (e.g. after a crash or the window being killed)
function Repair-StaleProxy {
    try {
        $p = Get-ItemProperty -Path $RegPath
        if ($p.ProxyEnable -eq 1 -and (Test-DeadLoopbackProxy $p.ProxyServer)) { Disable-Proxy }
    } catch {}
}

function Stop-Tunnel {
    if ($script:TunnelProc -and -not $script:TunnelProc.HasExited) {
        & taskkill.exe /PID $script:TunnelProc.Id /T /F 2>&1 | Out-Null
    }
    $script:TunnelProc = $null
    if ($script:TunnelPort) {
        try {
            Get-NetTCPConnection -LocalPort $script:TunnelPort -State Listen -ErrorAction Stop |
                ForEach-Object { & taskkill.exe /PID $_.OwningProcess /T /F 2>&1 | Out-Null }
        } catch {}
    }
    $script:TunnelPort = $null
}

# ---------------- Per-app tunnelling ----------------
# Chromium/Electron apps (Chrome, Edge, Brave, Discord, VS Code, ...) accept --proxy-server.
# While the tunnel is ON, chosen apps are (re)started with that flag and a watcher keeps doing
# it whenever they are opened again. When the tunnel is turned OFF they are restarted without it.

function Get-ProxyFlag([string]$proxy) {
    if ($proxy -match '^socks=(.+)$') { return "--proxy-server=socks5://" + $Matches[1] }
    if ($proxy -match '^\w+://') { return "--proxy-server=" + $proxy }
    return "--proxy-server=http://" + $proxy
}

function Get-ArgsOnly([string]$cl, [string]$exe) {
    $c = $cl.TrimStart()
    if ($c.StartsWith('"')) {
        $end = $c.IndexOf('"', 1)
        if ($end -gt 0) { return $c.Substring($end + 1).Trim() }
    }
    if ($exe -and $c.StartsWith($exe, [StringComparison]::OrdinalIgnoreCase)) { return $c.Substring($exe.Length).Trim() }
    $sp = $c.IndexOf(' ')
    if ($sp -gt 0) { return $c.Substring($sp + 1).Trim() }
    return ''
}

function Test-ChromiumApp([string]$path) {
    try {
        $dir = Split-Path -Parent $path
        $pat = '\.pak$|^icudtl\.dat$|^chrome_elf\.dll$|^msedge_elf\.dll$|^libcef\.dll$|^v8_context_snapshot'
        if (Get-ChildItem -Path $dir -File -ErrorAction Stop | Where-Object { $_.Name -match $pat }) { return $true }
        foreach ($d in (Get-ChildItem -Path $dir -Directory -ErrorAction Stop)) {
            if (Get-ChildItem -Path $d.FullName -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -match $pat }) { return $true }
        }
    } catch {}
    return $false
}

function Get-PackagedAumid([string]$exePath) {
    try {
        $pkg = Get-AppxPackage | Where-Object {
            $_.InstallLocation -and $exePath.StartsWith($_.InstallLocation, [StringComparison]::OrdinalIgnoreCase)
        } | Select-Object -First 1
        if (-not $pkg) { return $null }
        $rel = $exePath.Substring($pkg.InstallLocation.Length).TrimStart('\')
        $apps = @((Get-AppxPackageManifest $pkg).Package.Applications.Application)
        $app = $apps | Where-Object { $_.Executable -ieq $rel } | Select-Object -First 1
        if (-not $app) { $app = $apps | Select-Object -First 1 }
        return ($pkg.PackageFamilyName + '!' + $app.Id)
    } catch { return $null }
}

function Get-RunningApps {
    $skip = @('explorer','ApplicationFrameHost','TextInputHost','SystemSettings','ShellExperienceHost',
              'StartMenuExperienceHost','SearchHost','LockApp','powershell','pwsh','WindowsTerminal',
              'conhost','dwm','taskmgr','NetworkTunnel')
    $self = [System.Diagnostics.Process]::GetCurrentProcess().Id
    $out = @{}
    foreach ($p in (Get-Process -ErrorAction SilentlyContinue)) {
        try {
            if ($p.Id -eq $self) { continue }
            if ($p.MainWindowHandle -eq [IntPtr]::Zero) { continue }
            if ($skip -contains $p.ProcessName) { continue }
            $path = $p.MainModule.FileName
            if (-not $path) { continue }
            $key = $path.ToLowerInvariant()
            if ($out.ContainsKey($key)) { continue }
            $desc = $p.MainModule.FileVersionInfo.FileDescription
            if (-not $desc) { $desc = $p.ProcessName }
            $fn = [System.IO.Path]::GetFileName($path)
            $out[$key] = [pscustomobject]@{ Label = ("{0}  ({1})" -f $desc, $fn); Name = $fn; Path = $path }
        } catch {}
    }
    return @($out.Values | Sort-Object Label)
}

# Main (non-helper) processes of the chosen apps
function Get-AppProcs {
    if ($script:Apps.Count -eq 0) { return @() }
    $flt = (($script:Apps | ForEach-Object { "Name='" + ($_.Name -replace "'", "''") + "'" }) -join ' OR ')
    try { $list = Get-CimInstance -ClassName Win32_Process -Filter $flt -ErrorAction Stop } catch { return @() }
    $res = @()
    foreach ($p in $list) {
        $exe = [string]$p.ExecutablePath
        if (-not $exe) { continue }
        if ([string]$p.CommandLine -match '\s--type=') { continue }
        $known = $false
        foreach ($a in $script:Apps) { if ($a.Path -ieq $exe) { $known = $true; break } }
        if ($known) { $res += $p }
    }
    return $res
}

function Close-AppProcess([int]$id) {
    try {
        $gp = Get-Process -Id $id -ErrorAction Stop
        $closed = $gp.CloseMainWindow()
        if ($closed) {
            $end = (Get-Date).AddSeconds(5)
            while ((Get-Date) -lt $end -and -not $gp.HasExited) {
                [System.Windows.Forms.Application]::DoEvents()
                Start-Sleep -Milliseconds 200
            }
        }
        if (-not $gp.HasExited) { & taskkill.exe /PID $id /T /F 2>&1 | Out-Null }
    } catch {}
    Start-Sleep -Milliseconds 600
}

function Start-AppProcess([string]$path, [string]$argLine, $aumid) {
    if ($aumid) {
        try { [void][AppActivator]::Activate([string]$aumid, $argLine); return } catch { Write-Log ("Activate failed: " + $_) }
    }
    try {
        if ($argLine) { Start-Process -FilePath $path -ArgumentList $argLine -WorkingDirectory (Split-Path -Parent $path) }
        else { Start-Process -FilePath $path -WorkingDirectory (Split-Path -Parent $path) }
    } catch { Write-Log ("Start failed: " + $_) }
}

function Relaunch-App($p, [bool]$withProxy) {
    $path = [string]$p.ExecutablePath
    if (-not $path) { return }
    $a = Get-ArgsOnly ([string]$p.CommandLine) $path
    $a = ([regex]::Replace($a, $LoopFlagStrip, '')).Trim()
    if ($withProxy -and $script:ProxyFlag) { $a = ($a + ' ' + $script:ProxyFlag).Trim() }
    $aumid = $null
    foreach ($x in $script:Apps) { if ($x.Path -ieq $path) { $aumid = $x.Aumid; break } }
    Close-AppProcess ([int]$p.ProcessId)
    Start-AppProcess $path $a $aumid
}

# Put every running chosen app behind the tunnel (used right after TURN ON)
function Tunnel-Apps {
    foreach ($p in (Get-AppProcs)) {
        if ([string]$p.CommandLine -match '--proxy-server=') { continue }
        Relaunch-App $p $true
    }
}

function Get-AppLabel([string]$path) {
    foreach ($x in $script:Apps) { if ($x.Path -ieq $path) { return $x.Label } }
    return [System.IO.Path]::GetFileName($path)
}

# Put the Windows proxy back to what it was before we started (used on stop and to undo tools that change it)
function Restore-SystemProxy {
    try {
        if ($script:Prev) {
            if ($null -ne $script:Prev.Server) {
                Set-ItemProperty -Path $RegPath -Name ProxyServer -Value $script:Prev.Server
            } else {
                Remove-ItemProperty -Path $RegPath -Name ProxyServer -ErrorAction SilentlyContinue
            }
            $en = 0
            if ($null -ne $script:Prev.Enable) { $en = [int]$script:Prev.Enable }
            Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value $en -Type DWord
        }
    } catch {}
    Refresh-Proxy
}

# In "only chosen apps" mode the Windows proxy must stay untouched. Some tools (GreenTunnel) switch it on
# by themselves, which would tunnel the whole PC, so undo that whenever we see it.
function Undo-ToolSystemProxy {
    if ($script:Mode -ne 'apps' -or -not $script:Prev -or -not $script:ToolProxy) { return }
    try {
        $addr = ($script:ToolProxy -replace '^socks=', '')
        $p = Get-ItemProperty -Path $RegPath
        if ([int]$p.ProxyEnable -eq 1 -and ([string]$p.ProxyServer).Contains($addr)) { Restore-SystemProxy }
    } catch {}
}

# Apps that were already open when you turned the tunnel on are left alone (if you chose that).
# This keeps the "close and reopen" hint on the status card up to date.
function Update-WaitNote {
    foreach ($k in @($script:Ignore.Keys)) {
        if (-not (Get-Process -Id ([int]$k) -ErrorAction SilentlyContinue)) { $script:Ignore.Remove($k) }
    }
    $names = @($script:Ignore.Values | ForEach-Object { ([string]$_ -replace '\s*\(.*\)$', '') } | Select-Object -Unique)
    $new = ''
    if ($names.Count -gt 0) { $new = "Reopen to tunnel: " + ($names -join ', ') }
    if ($new -ne $script:WaitNote) {
        $script:WaitNote = $new
        if ($script:IsOn -and $script:Mode -eq 'apps') {
            if ($new) { $lblSub.Text = $new } else { $lblSub.Text = "Your chosen apps are tunnelled" }
        }
    }
}

# Take chosen apps back out of the tunnel. $onlyDead = only those pointing at a proxy that is no longer there
function Restore-Apps([bool]$onlyDead, [bool]$ask) {
    $todo = @()
    foreach ($p in (Get-AppProcs)) {
        $cl = [string]$p.CommandLine
        if ($cl -match $LoopFlagRx) { $flagPort = [int]$Matches[1] } else { continue }
        if ($onlyDead -and (Test-Port $flagPort)) { continue }
        $todo += $p
    }
    if ($todo.Count -eq 0) { return }
    if ($ask) {
        $names = (@($todo | ForEach-Object { ([string](Get-AppLabel ([string]$_.ExecutablePath)) -replace '\s*\(.*\)$', '') } | Select-Object -Unique)) -join ', '
        $r = [TunnelUi.DarkDialog]::Show("$names is open through the tunnel.`n`nRestart it now so it goes back to normal internet?`n`nYes = restart now`nNo = leave it (it will have no internet until you close and reopen it)", "Network Tunnel", "YesNo")
        if ($r -ne 'Yes') { return }
    }
    foreach ($p in $todo) { Relaunch-App $p $false }
}

# Runs on every tick while ON: catches apps that were closed and opened again.
# The slow CIM scan only runs once a NEW process of a chosen app actually appears, found via a cheap
# GetProcessesByName check, so the timer can tick every 50 ms without it costing much.
function Watch-Apps {
    if (-not $script:IsOn -or $script:Mode -ne 'apps' -or $script:Busy) { return }
    $fresh = $false
    foreach ($a in $script:Apps) {
        $nm = [System.IO.Path]::GetFileNameWithoutExtension($a.Path)
        foreach ($pr in [System.Diagnostics.Process]::GetProcessesByName($nm)) {
            if (-not $script:SeenPids.ContainsKey($pr.Id)) { $script:SeenPids[$pr.Id] = $true; $fresh = $true }
        }
    }
    if (-not $fresh) { return }
    $script:Busy = $true
    try {
        Undo-ToolSystemProxy
        Update-WaitNote
        foreach ($p in (Get-AppProcs)) {
            if ([string]$p.CommandLine -match '--proxy-server=') { continue }
            if ($script:Ignore.ContainsKey([int]$p.ProcessId)) { continue }
            $now = Get-Date
            for ($i = $script:Restarts.Count - 1; $i -ge 0; $i--) {
                if (($now - $script:Restarts[$i]).TotalSeconds -gt 60) { $script:Restarts.RemoveAt($i) }
            }
            if ($script:Restarts.Count -ge 6) {
                $timer.Stop()
                [TunnelUi.DarkDialog]::Show("An app keeps restarting without the tunnel setting, so automatic tunnelling was paused.`n`nIt probably does not support it. Remove it from the list.", "Network Tunnel", "OK") | Out-Null
                return
            }
            [void]$script:Restarts.Add($now)
            $btn.Enabled = $false
            Relaunch-App $p $true
        }
    } catch { Write-Log ($_ | Out-String) }
    finally { $script:Busy = $false; $btn.Enabled = $true }
}

function Add-AppEntry([string]$path, [string]$label) {
    foreach ($a in $script:Apps) { if ($a.Path -ieq $path) { return } }
    if (-not (Test-ChromiumApp $path)) {
        $r = [TunnelUi.DarkDialog]::Show("This does not look like a Chrome/Edge/Electron-based app, so it probably can't be tunnelled on its own (it may even fail to open).`n`nAdd it anyway?", "Network Tunnel", "YesNo")
        if ($r -ne 'Yes') { return }
    }
    $aumid = $null
    if ($path -match '\\WindowsApps\\') { $aumid = Get-PackagedAumid $path }
    $item = [pscustomobject]@{ Name = [System.IO.Path]::GetFileName($path); Path = $path; Label = $label; Aumid = $aumid }
    [void]$script:Apps.Add($item)
    $row = New-Object TunnelUi.AppRow
    $row.Path = $path; $row.Label = $label; $row.Name = $item.Name; $row.Aumid = $aumid
    [void]$lstApps.Rows.Add($row)
    $lstApps.Refresh2()
    Save-Settings
}

function Refresh-Running {
    $script:Running = @(Get-RunningApps)
    $appPick.Items.Clear()
    foreach ($r in $script:Running) { [void]$appPick.Items.Add($r.Label) }
}

# ---------------- Settings ----------------
function Save-Settings {
    try {
        New-Item -ItemType Directory -Path $SettingsDir -Force | Out-Null
        $modeName = 'whole'
        if ($modeCombo.SelectedIndex -eq 1) { $modeName = 'apps' }
        $appsOut = @()
        foreach ($a in $script:Apps) { $appsOut += @{ Name = $a.Name; Path = $a.Path; Label = $a.Label; Aumid = $a.Aumid } }
        @{ Preset = [string]$combo.SelectedItem; Cmd = $txtCmd.Text; Proxy = $txtProxy.Text; Mode = $modeName; RestartOpen = $chkRestart.Checked; Apps = $appsOut } |
            ConvertTo-Json -Depth 4 | Set-Content -Path $SettingsFile -Encoding UTF8
    } catch {}
}

function New-AppIcon([bool]$on) {
    $bmp = New-Object System.Drawing.Bitmap 32, 32
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = "AntiAlias"
    if ($on) { $col = [System.Drawing.Color]::FromArgb(34, 197, 94) } else { $col = [System.Drawing.Color]::FromArgb(110, 115, 130) }
    $br = New-Object System.Drawing.SolidBrush $col
    $g.FillEllipse($br, 1, 1, 30, 30)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), 3
    $pen.StartCap = "Round"; $pen.EndCap = "Round"
    $g.DrawArc($pen, 9, 9, 14, 14, -55, 290)
    $g.DrawLine($pen, 16, 6, 16, 15)
    $g.Dispose()
    $h = $bmp.GetHicon()
    $icon = [System.Drawing.Icon]::FromHandle($h).Clone()
    [WinInet]::DestroyIcon($h) | Out-Null
    $bmp.Dispose()
    return $icon
}

# Keeps the "Proxy: ..." / "Tool: ..." chips on the status card current
function Update-Chips {
    $pv = if ($txtProxy.Text) { $txtProxy.Text } else { "none" }
    $w.SetChips("Proxy: $pv", "Tool: $([string]$combo.SelectedItem)")
}

# Keeps the bottom status bar current
function Update-StatusBar {
    if ($script:IsOn) {
        $w.Bar.StatusDot.State = 2
        $w.Bar.LblLeft.Text = "$([string]$combo.SelectedItem) listening on $($txtProxy.Text)"
    } else {
        $w.Bar.StatusDot.State = 0
        $w.Bar.LblLeft.Text = "Not connected"
    }
    $w.Bar.LblRight.Text = "Bypass blocked apps and sites"
}

function Set-UiState([bool]$on) {
    $script:IsOn = $on
    if ($on) {
        $w.SetPowerState($true)
        $lblStatus.Text = "Connected"
        $lblStatus.ForeColor = [TunnelUi.Theme]::Text
        if ($script:Mode -eq 'apps') {
            if ($script:WaitNote) { $lblSub.Text = $script:WaitNote } else { $lblSub.Text = "Your chosen apps are tunnelled through $([string]$combo.SelectedItem)" }
        } else { $lblSub.Text = "Your PC is tunnelled through $([string]$combo.SelectedItem)" }
        $newIcon = New-AppIcon $true
    } else {
        $w.SetPowerState($false)
        $lblStatus.Text = "Disconnected"
        $lblStatus.ForeColor = [TunnelUi.Theme]::Text
        $lblSub.Text = "Normal internet, no tunnel"
        $newIcon = New-AppIcon $false
    }
    try {
        $trayIcon.Icon = $newIcon
        if ($on) { $miToggle.Text = "Turn OFF"; $trayIcon.Text = "Network Tunnel - ON" }
        else     { $miToggle.Text = "Turn ON";  $trayIcon.Text = "Network Tunnel - OFF" }
    } catch {}
    try { $form.Icon = $newIcon.Clone() } catch {}
    $w.SetLocked($on)
    Update-StatusBar
}

# How to start this app again (works for both the .ps1 and the compiled .exe)
function Get-SelfLaunch([string]$extra) {
    if ($script:IsExe) { return @{ File = $SelfPath; Args = $extra } }
    $a = ('-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "{0}" {1}' -f $SelfPath, $extra).Trim()
    return @{ File = 'powershell.exe'; Args = $a }
}

function Set-Startup([bool]$enable) {
    if ($enable) {
        $la = Get-SelfLaunch '-AutoOn -Tray'
        $ws = New-Object -ComObject WScript.Shell
        $s = $ws.CreateShortcut($StartupLnk)
        $s.TargetPath = $la.File
        $s.Arguments = $la.Args
        $s.WorkingDirectory = $SelfDir
        $s.Save()
    } else {
        Remove-Item $StartupLnk -ErrorAction SilentlyContinue
    }
}

function Get-ToolLogTail {
    try {
        if (Test-Path $ToolLog) {
            $fs = New-Object System.IO.FileStream($ToolLog, 'Open', 'Read', 'ReadWrite')
            $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8)
            $raw = $sr.ReadToEnd()
            $sr.Close(); $fs.Close()
            $raw = [regex]::Replace($raw, '\x1B\[[0-9;?]*[A-Za-z]', '')
            $t = @($raw -split "`r?`n" | Where-Object { $_ -and $_.Trim() } | Select-Object -Last 6)
            if ($t.Count -gt 0) { return ($t -join "`n") }
        }
    } catch {}
    return ''
}

# Starts the tunnel tool hidden. The command goes into a small .cmd file, so no quoting tricks are needed,
# and the usual Node/npm folders are added to PATH (an .exe or startup entry may not have them).
function Start-Tool([string]$cmd) {
    New-Item -ItemType Directory -Path $SettingsDir -Force | Out-Null
    Remove-Item -Path $ToolLog -Force -ErrorAction SilentlyContinue
    $extra = @()
    $cands = @()
    if ($env:APPDATA)      { $cands += (Join-Path $env:APPDATA 'npm') }
    if ($env:ProgramFiles) { $cands += (Join-Path $env:ProgramFiles 'nodejs') }
    if (${env:ProgramFiles(x86)}) { $cands += (Join-Path ${env:ProgramFiles(x86)} 'nodejs') }
    if ($env:LOCALAPPDATA) { $cands += (Join-Path $env:LOCALAPPDATA 'Programs\nodejs') }
    foreach ($d in $cands) { if (Test-Path $d) { $extra += $d } }
    $lines = @('@echo off', 'chcp 65001 >nul')
    if ($extra.Count -gt 0) { $lines += ('set "PATH=%PATH%;' + ($extra -join ';') + '"') }
    $lines += ('cd /d "' + $SettingsDir + '"')
    $lines += ($cmd + ' > "' + $ToolLog + '" 2>&1')
    $runner = Join-Path $SettingsDir 'run-tool.cmd'
    [System.IO.File]::WriteAllLines($runner, [string[]]$lines, (New-Object System.Text.UTF8Encoding($false)))
    return (Start-Process -FilePath $runner -WindowStyle Hidden -PassThru)
}

# Quick check that the proxy really passes traffic (informational only). $null = cannot test this kind of proxy.
function Test-TunnelWorks([string]$proxy) {
    try {
        if (-not $proxy -or $proxy -match '^socks=') { return $null }
        $addr = ($proxy -replace '^\w+://', '')
        $req = [System.Net.HttpWebRequest]::Create('https://www.cloudflare.com/cdn-cgi/trace')
        $req.Proxy = New-Object System.Net.WebProxy("http://" + $addr)
        $req.Timeout = 8000
        $req.UserAgent = 'NetworkTunnel'
        $res = $req.GetResponse()
        $ok = ([int]$res.StatusCode -eq 200)
        $res.Close()
        return $ok
    } catch { return $false }
}

# Runs while ON: if the tunnel tool dies, turn everything off so the internet never points at a dead proxy
function Watch-Tool {
    if (-not $script:IsOn -or $script:Busy) { return }
    $dead = $false
    if ($script:ToolProxy -match '(\d+)$') {
        if (-not (Test-Port ([int]$Matches[1]))) { $dead = $true }
    } elseif ($script:TunnelProc -and $script:TunnelProc.HasExited) { $dead = $true }
    if (-not $dead) { $script:ToolDown = 0; return }
    $script:ToolDown++
    if ($script:ToolDown -lt 2) { return }
    $tail = Get-ToolLogTail
    Turn-Off
    $msg = "The tunnel tool stopped, so the tunnel was turned off and your normal internet is back."
    if ($tail) { $msg = $msg + "`n`nWhat the tool said:`n" + $tail }
    [TunnelUi.DarkDialog]::Show($msg, "Network Tunnel", "OK") | Out-Null
}

function Fail-Start([string]$msg) {
    $tail = Get-ToolLogTail
    if ($tail) { $msg = $msg + "`n`nWhat the tool said:`n" + $tail }
    Stop-Tunnel
    Restore-SystemProxy
    $script:Prev = $null
    [TunnelUi.DarkDialog]::Show($msg, "Network Tunnel", "OK") | Out-Null
    Set-UiState $false
    $btn.Enabled = $true
}

function Turn-On {
    $cmd   = $txtCmd.Text.Trim()
    $proxy = $txtProxy.Text.Trim()
    $needAdmin = $presets[[string]$combo.SelectedItem].Admin
    $appsMode = ($modeCombo.SelectedIndex -eq 1)

    if (-not $cmd -and -not $proxy) {
        [TunnelUi.DarkDialog]::Show("Enter a command, a proxy address, or both.", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($proxy -and $proxy -notmatch '(\d+)$') {
        [TunnelUi.DarkDialog]::Show("Proxy address must end with a port, e.g. 127.0.0.1:8000", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($appsMode -and -not $proxy) {
        [TunnelUi.DarkDialog]::Show("Tunnelling only chosen apps needs a proxy tool (like GreenTunnel). For GoodbyeDPI use 'Whole PC'.", "Network Tunnel", "OK") | Out-Null
        return
    }
    if ($appsMode -and $script:Apps.Count -eq 0) {
        [TunnelUi.DarkDialog]::Show("Add at least one app to the list first.", "Network Tunnel", "OK") | Out-Null
        return
    }

    # Packet-level tools need administrator rights: restart this app elevated
    if ($needAdmin -and -not (Test-Admin)) {
        Save-Settings
        try {
            $la = Get-SelfLaunch '-AutoOn'
            if ($la.Args) { Start-Process -FilePath $la.File -ArgumentList $la.Args -Verb RunAs -ErrorAction Stop }
            else { Start-Process -FilePath $la.File -Verb RunAs -ErrorAction Stop }
            $form.Close()
        } catch {
            [TunnelUi.DarkDialog]::Show("This tool needs administrator rights, and the request was cancelled.", "Network Tunnel", "OK") | Out-Null
        }
        return
    }

    $btn.Enabled = $false
    $lblStatus.Text = "Starting..."
    $lblStatus.ForeColor = [System.Drawing.Color]::DarkOrange
    [System.Windows.Forms.Application]::DoEvents()

    $script:Mode = 'whole'
    if ($appsMode) { $script:Mode = 'apps' }
    $script:ToolProxy = $proxy
    $script:TestOk = $null

    # Remember the ORIGINAL proxy settings before anything is started.
    # A leftover entry pointing at a dead/our own local proxy is never treated as "original".
    if ($proxy) {
        $p = Get-ItemProperty -Path $RegPath
        $en = $p.ProxyEnable; $srv = $p.ProxyServer
        if ($en -eq 1 -and ($srv -eq $proxy -or (Test-DeadLoopbackProxy $srv))) { $en = 0; $srv = $null }
        $script:Prev = @{ Enable = $en; Server = $srv }
    }

    if ($cmd) {
        try {
            $script:TunnelProc = Start-Tool $cmd
        } catch {
            Fail-Start "Could not start: $cmd`n$_"
            return
        }
    }

    if ($proxy) {
        $null = $proxy -match '(\d+)$'
        $port = [int]$Matches[1]
        if ($cmd) { $script:TunnelPort = $port }
        $ready = $false
        $end = (Get-Date).AddSeconds(40)
        while ((Get-Date) -lt $end) {
            if (Test-Port $port) { $ready = $true; break }
            if ($script:TunnelProc -and $script:TunnelProc.HasExited) {
                Start-Sleep -Milliseconds 700
                if (Test-Port $port) { $ready = $true }
                break
            }
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 300
        }
        if (-not $ready) {
            $tl = Get-ToolLogTail
            $hint = "The tunnel tool did not start, so nothing is listening on port $port.`n`nCheck that it is installed and that the command and proxy address are right."
            if ($tl -match 'not recognized|not found|cannot find|No such file') {
                $hint = "Windows cannot find the tool `"$cmd`".`n`nInstall it (for GreenTunnel: install Node.js, then run  npm i -g green-tunnel  in a terminal) or type the full path to it in the START COMMAND box."
            }
            Fail-Start $hint
            return
        }
        $script:TestOk = Test-TunnelWorks $proxy
    } elseif ($script:TunnelProc) {
        # Packet-level tool: make sure it stays running
        $end = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $end) {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 200
        }
        if ($script:TunnelProc.HasExited) {
            Fail-Start "The tool stopped right after starting.`n`nCheck the command (use the full path if it is not in PATH) and that it is allowed to run."
            return
        }
    }

    if ($appsMode) {
        # Some tools switch the Windows proxy on right after they start: wait a moment and undo it
        $end = (Get-Date).AddSeconds(1.5)
        while ((Get-Date) -lt $end) {
            [System.Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 150
        }
        Undo-ToolSystemProxy
    }

    if ($proxy -and -not $appsMode) {
        Set-ItemProperty -Path $RegPath -Name ProxyServer -Value $proxy
        Set-ItemProperty -Path $RegPath -Name ProxyEnable -Value 1 -Type DWord
        Refresh-Proxy
    }

    if ($appsMode) {
        $script:ProxyFlag = Get-ProxyFlag $proxy
        $script:Ignore = @{}
        $script:WaitNote = ''
        $script:SeenPids = @{}
        $script:Busy = $true
        try {
            foreach ($p in (Get-AppProcs)) {
                if ([string]$p.CommandLine -match '--proxy-server=') { continue }
                if ($chkRestart.Checked) {
                    $lblStatus.Text = "Restarting your apps..."
                    [System.Windows.Forms.Application]::DoEvents()
                    Relaunch-App $p $true
                } else {
                    $script:Ignore[[int]$p.ProcessId] = Get-AppLabel ([string]$p.ExecutablePath)
                }
            }
        } catch { Write-Log ($_ | Out-String) }
        finally { $script:Busy = $false }
        Update-WaitNote
        $script:Restarts.Clear()
        $script:SeenPids = @{}
        foreach ($a in $script:Apps) {
            $nm = [System.IO.Path]::GetFileNameWithoutExtension($a.Path)
            foreach ($pr in [System.Diagnostics.Process]::GetProcessesByName($nm)) { $script:SeenPids[$pr.Id] = $true }
        }
        $timer.Start()
    }

    Save-Settings
    $script:ToolDown = 0
    $timer.Start()
    Set-UiState $true
    if ($script:TestOk -eq $false) {
        $lblSub.Text = "On, but a test request failed"
        Write-Log "Test request through the tunnel failed (tool is listening on the port)."
    }
    $btn.Enabled = $true
}

function Turn-Off {
    $timer.Stop()

    # 0) Take chosen apps out of the tunnel first, so they never point at a dead proxy
    if ($script:Mode -eq 'apps') {
        $script:Busy = $true
        try { Restore-Apps $false $true } catch { Write-Log ($_ | Out-String) }
        finally { $script:Busy = $false }
    }

    # 1) Restore the Windows proxy settings first, so internet never points at a dead proxy
    Restore-SystemProxy
    $script:Prev = $null

    # 2) Stop the tunnel tool
    Stop-Tunnel

    # 3) Final check: never leave a dead local proxy behind
    Repair-StaleProxy
    $script:Mode = 'whole'
    $script:Ignore = @{}
    $script:WaitNote = ''
    Set-UiState $false
}

# ---------------- UI ----------------
[System.Windows.Forms.Application]::SetUnhandledExceptionMode([System.Windows.Forms.UnhandledExceptionMode]::CatchException)
[System.Windows.Forms.Application]::add_ThreadException({ param($s2, $e2) Write-Log $e2.Exception.ToString() })

$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 50

$w = New-Object TunnelUi.MainWindow
$w.Text = "Network Tunnel  v8"
$form = $w   # every $form.* call below (tray/mutex/FormClosing/etc.) runs against the real window

# ---- control aliases, so the logic functions above need no further changes ----
$combo      = $w.ToolSelect
$txtCmd     = $w.TxtCmd
$txtProxy   = $w.TxtProxy
$modeCombo  = $w.ModeSeg
$chkAuto    = $w.ChkAuto
$chkRestart = $w.ChkRestart
$btn        = $w.BtnToggle
$lblStatus  = $w.LblStatus
$lblSub     = $w.LblSub
$lblAdmin   = $w.LblAdmin
$appPick    = $w.AppPick
$lstApps    = $w.ListApps
$btnAdd     = $w.BtnAdd
$btnBrowse  = $w.BtnBrowse
$btnRemove  = $w.BtnRemove

foreach ($k in $presets.Keys) { [void]$combo.Items.Add($k) }

# ---------------- Tray icon ----------------
$trayIcon = New-Object System.Windows.Forms.NotifyIcon
$menu = New-Object System.Windows.Forms.ContextMenuStrip
[TunnelUi.Theme]::StyleMenu($menu)
$miToggle = New-Object System.Windows.Forms.ToolStripMenuItem("Turn ON")
$miToggle.Font = [TunnelUi.Theme]::Body(9, $true)
$miShow = New-Object System.Windows.Forms.ToolStripMenuItem("Open app")
$miExit = New-Object System.Windows.Forms.ToolStripMenuItem("Exit")
[void]$menu.Items.Add($miToggle)
[void]$menu.Items.Add($miShow)
[void]$menu.Items.Add((New-Object System.Windows.Forms.ToolStripSeparator))
[void]$menu.Items.Add($miExit)
$trayIcon.ContextMenuStrip = $menu
$script:BalloonShown = $false

function Show-Window {
    $form.Opacity = 1
    $form.ShowInTaskbar = $true
    $form.Show()
    $form.WindowState = "Normal"
    $form.Activate()
}

# ---------------- Events ----------------
$miToggle.Add_Click({
    if (-not $btn.Enabled) { return }
    if ($script:IsOn) { Turn-Off } else { Turn-On }
})
$miShow.Add_Click({ Show-Window })
$trayIcon.Add_DoubleClick({ Show-Window })
$miExit.Add_Click({ $form.Close() })

# Minimize -> hide to the tray
$form.Add_Resize({
    if ($form.WindowState -eq "Minimized" -and $form.Visible) {
        $form.Hide()
        if (-not $script:BalloonShown) {
            $script:BalloonShown = $true
            $trayIcon.ShowBalloonTip(2500, "Network Tunnel", "Still running here. Right-click the icon for On/Off.", "Info")
        }
    }
})

$combo.Add_SelectedIndexChanged({
    $v = $presets[[string]$combo.SelectedItem]
    $txtCmd.Text = $v.Cmd
    $txtProxy.Text = $v.Proxy
    if ($v.Admin) { $lblAdmin.Text = "Asks for administrator permission" } else { $lblAdmin.Text = "" }
    if (-not $v.Proxy -and $modeCombo.SelectedIndex -eq 1) { $modeCombo.SelectedIndex = 0 }
    Update-Chips
})
$txtProxy.add_TextChanged({ Update-Chips })

$appPick.Add_DropDown({ Refresh-Running })

$btnAdd.Add_Click({
    $i = $appPick.SelectedIndex
    if ($i -lt 0 -or $i -ge $script:Running.Count) {
        [TunnelUi.DarkDialog]::Show("Open the app first, then open the Running apps list and pick it.", "Network Tunnel", "OK") | Out-Null
        return
    }
    $r = $script:Running[$i]
    Add-AppEntry $r.Path $r.Label
})

$btnBrowse.Add_Click({
    $dlg = New-Object System.Windows.Forms.OpenFileDialog
    $dlg.Filter = "Programs (*.exe)|*.exe"
    $dlg.Title = "Choose the app (.exe)"
    if ($dlg.ShowDialog() -eq 'OK') {
        $path = $dlg.FileName
        $desc = ''
        try { $desc = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($path).FileDescription } catch {}
        if (-not $desc) { $desc = [System.IO.Path]::GetFileNameWithoutExtension($path) }
        Add-AppEntry $path $desc
    }
})

$lstApps.add_FilesDropped({
    param($s, $files)
    foreach ($path in $files) {
        $desc = ''
        try { $desc = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($path).FileDescription } catch {}
        if (-not $desc) { $desc = [System.IO.Path]::GetFileNameWithoutExtension($path) }
        Add-AppEntry $path $desc
    }
})

$btnRemove.Add_Click({
    $i = $lstApps.SelectedIndex
    if ($i -ge 0) {
        $script:Apps.RemoveAt($i)
        $lstApps.Rows.RemoveAt($i)
        $lstApps.Refresh2()
        Save-Settings
    }
})
$lstApps.add_RemoveRequested({
    param($s, $i)
    if ($i -ge 0 -and $i -lt $script:Apps.Count) {
        $script:Apps.RemoveAt($i)
        $lstApps.Rows.RemoveAt($i)
        $lstApps.Refresh2()
        Save-Settings
    }
})

$btn.Add_Click({ if ($script:IsOn) { Turn-Off } else { Turn-On } })

$chkAuto.Add_CheckedChanged({
    if ($chkAuto.Checked) { Save-Settings }
    Set-Startup $chkAuto.Checked
})
$chkRestart.add_CheckedChanged({ Save-Settings })

$timer.Add_Tick({ try { Watch-Tool; Watch-Apps } catch { Write-Log ($_ | Out-String) } })

$form.Add_FormClosing({
    if ($script:IsOn) { Turn-Off }
    $trayIcon.Visible = $false
    $trayIcon.Dispose()
    try { $script:Mutex.ReleaseMutex() } catch {}
})

$form.Add_Shown({
    if ($AutoOn) { Turn-On }
    if ($Tray -and $form.Visible) { $form.Hide() }
})

# Load the last used settings (also used by auto-start)
$combo.SelectedIndex = 0
if (Test-Path $SettingsFile) {
    try {
        $saved = Get-Content -Path $SettingsFile -Raw | ConvertFrom-Json
        $i = $combo.Items.IndexOf([string]$saved.Preset)
        if ($i -ge 0) { $combo.SelectedIndex = $i }
        $txtCmd.Text = [string]$saved.Cmd
        $txtProxy.Text = [string]$saved.Proxy
        foreach ($a in @($saved.Apps)) {
            if ($a -and $a.Path) {
                $item = [pscustomobject]@{ Name = [string]$a.Name; Path = [string]$a.Path; Label = [string]$a.Label; Aumid = $a.Aumid }
                [void]$script:Apps.Add($item)
                $row = New-Object TunnelUi.AppRow
                $row.Path = $item.Path; $row.Label = $item.Label; $row.Name = $item.Name; $row.Aumid = $item.Aumid
                [void]$lstApps.Rows.Add($row)
            }
        }
        $lstApps.Refresh2()
        if ($null -ne $saved.RestartOpen) { $chkRestart.Checked = [bool]$saved.RestartOpen }
        if ([string]$saved.Mode -eq 'apps' -and $txtProxy.Text) { $modeCombo.SelectedIndex = 1 }
    } catch { Write-Log ($_ | Out-String) }
}
if ($modeCombo.SelectedIndex -lt 0) { $modeCombo.SelectedIndex = 0 }
$w.UpdateAppsSection()
Update-Chips
Update-StatusBar

# Refresh an older startup shortcut
if ($chkAuto.Checked) { try { Set-Startup $true } catch {} }

# A second launch asks this copy to show its window
$script:ShowTimer = New-Object System.Windows.Forms.Timer
$script:ShowTimer.Interval = 500
$script:ShowTimer.Add_Tick({ if ($script:ShowEvent.WaitOne(0)) { Show-Window } })
$script:ShowTimer.Start()

if ($Tray) { $form.Opacity = 0; $form.ShowInTaskbar = $false }
$trayIcon.Visible = $true

Repair-StaleProxy
try { Restore-Apps $true $false } catch { Write-Log ($_ | Out-String) }
Set-UiState $false
[System.Windows.Forms.Application]::Run($form)
