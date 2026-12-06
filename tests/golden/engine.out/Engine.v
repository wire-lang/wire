`timescale 1ns / 1ns
module Engine (
    input wire clk,
    input wire rst,
    input wire [71:0] k,
    output wire [7:0] count,
    output wire [127:0] noise,
    output wire [71:0] mac,
    output wire [99:0] word,
    output wire [7:0] late
);
    reg [99:0] \table  [0:3];
    initial begin
        \table [0] = 100'd1;
        \table [1] = 100'd18446744073709551616;
        \table [2] = 100'd633825300114114700748351602688;
        \table [3] = 100'd12345;
    end
    reg [7:0] c;
    initial c = 8'd0;
    reg [127:0] x;
    initial x = 128'd210306068529402873165736369884012333108;
    reg [71:0] acc;
    initial acc = 72'd1;
    reg [7:0] l;
    wire [1:0] _t25 = c[1:0];
    wire [7:0] _t11 = c + 8'd1;
    wire [127:0] _t13 = x << 5'd23;
    wire [127:0] t = x ^ _t13;
    wire [127:0] _t17 = t >> 5'd17;
    wire [127:0] _t18 = t ^ _t17;
    wire [127:0] _t20 = x >> 5'd26;
    wire [127:0] _t21 = _t18 ^ _t20;
    wire [71:0] _t22 = acc * k;
    wire [71:0] _t23 = {64'd0, c};
    wire [71:0] _t24 = _t22 + _t23;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
            x <= 128'd210306068529402873165736369884012333108;
            acc <= 72'd1;
        end else begin
            c <= _t11;
            x <= _t21;
            acc <= _t24;
        end
    end
    always @(posedge clk) begin
        l <= c;
    end
    assign count = c;
    assign noise = x;
    assign mac = acc;
    assign word = \table [_t25];
    assign late = l;
endmodule
