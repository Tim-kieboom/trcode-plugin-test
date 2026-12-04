namespace Fx.Tests;

public class CalcTests
{
    [Fact]
    public void Add_works()
    {
        Assert.Equal(3, Calc.Add(1, 2));
    }

    [Fact]
    public void Add_fails()
    {
        Assert.Equal(4, Calc.Add(1, 2));
    }

    [Theory]
    [InlineData(1, 1, 2)]
    [InlineData(2, 2, 5)]
    public void Add_theory(int a, int b, int want)
    {
        Assert.Equal(want, Calc.Add(a, b));
    }

    [Fact(Skip = "not now")]
    public void Skipped_one()
    {
    }

    [Fact]
    public void Throws_one()
    {
        throw new InvalidOperationException("boom");
    }
}

public class Inner
{
    public class Deeper
    {
        [Fact]
        public void Nested_works()
        {
            Assert.True(true);
        }
    }
}
