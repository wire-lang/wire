// Top  (generate.wire)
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
    wire [7:0] Shift_0_q;
    Shift__N_3 Shift_0 (.clk(clk), .rst(rst), .d(d), .q(Shift_0_q));
    wire [7:0] Chain_0_q;
    Chain__N_2 Chain_0 (.clk(clk), .rst(rst), .d(d), .q(Chain_0_q));
    wire [7:0] Pop_0_count;
    Pop__N_8 Pop_0 (.a(d), .count(Pop_0_count));
    wire Parity_0_odd;
    Parity__N_8 Parity_0 (.a(d), .odd(Parity_0_odd));
    wire [23:0] Spread_0_y;
    Spread__N_3 Spread_0 (.a(d), .y(Spread_0_y));
    assign shifted = Shift_0_q;
    assign chained = Chain_0_q;
    assign ones = Pop_0_count;
    assign odd = Parity_0_odd;
    assign spread = Spread_0_y;
endmodule
