using System.ComponentModel;

namespace Scrippiscrappa.WinUI.Models;

public sealed class TransferRow : INotifyPropertyChanged
{
    private double _percent;
    private bool _isIndeterminate = true;
    private string _sizeText = string.Empty;

    public TransferRow(string url)
    {
        Url = url;
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public string Url { get; }

    public double Percent
    {
        get => _percent;
        private set
        {
            if (_percent != value)
            {
                _percent = value;
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Percent)));
            }
        }
    }

    public bool IsIndeterminate
    {
        get => _isIndeterminate;
        private set
        {
            if (_isIndeterminate != value)
            {
                _isIndeterminate = value;
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsIndeterminate)));
            }
        }
    }

    public string SizeText
    {
        get => _sizeText;
        private set
        {
            if (_sizeText != value)
            {
                _sizeText = value;
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(SizeText)));
            }
        }
    }

    public void Update(long received, long? total)
    {
        if (total is > 0)
        {
            Percent = Math.Min(100, received * 100.0 / total.Value);
            IsIndeterminate = false;
            SizeText = $"{Formatting.FormatSize(received)} / {Formatting.FormatSize(total.Value)}";
        }
        else
        {
            Percent = 0;
            IsIndeterminate = true;
            SizeText = Formatting.FormatSize(received);
        }
    }
}
