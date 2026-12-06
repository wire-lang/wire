`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] shifted,
    output wire [7:0] chained,
    output wire [7:0] ones,
    output wire odd,
    output wire [23:0] spread
);
    wire [7:0] _t7;
    wire [7:0] _t9;
    wire [7:0] _t11;
    wire _t13;
    wire [23:0] _t15;
    Shift__N_3 _i0 (.clk(clk), .rst(rst), .d(d), .q(_t7));
    Chain__N_2 _i1 (.clk(clk), .rst(rst), .d(d), .q(_t9));
    Pop__N_8 _i2 (.a(d), .count(_t11));
    Parity__N_8 _i3 (.a(d), .odd(_t13));
    Spread__N_3 _i4 (.a(d), .y(_t15));
    assign shifted = _t7;
    assign chained = _t9;
    assign ones = _t11;
    assign odd = _t13;
    assign spread = _t15;
endmodule
