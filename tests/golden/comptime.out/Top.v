// Top  (comptime.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [1:0] i,
    output wire [7:0] t,
    output wire [9:0] s,
    output wire [3:0] c,
    output wire [7:0] u,
    output wire [7:0] d,
    output wire [7:0] w
);
    wire [7:0] Step_0_y;
    Step__F_2up__LIMIT_12 Step_0 (.clk(clk), .rst(rst), .x(a), .y(Step_0_y));
    wire [7:0] Step_1_y;
    Step__F_4down__LIMIT_250 Step_1 (.clk(clk), .rst(rst), .x(a), .y(Step_1_y));
    wire [7:0] Step_2_y;
    Step__F_5twice_u8__LIMIT_100 Step_2 (.clk(clk), .rst(rst), .x(a), .y(Step_2_y));
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] t_t0 = 32'hc82a1105 >> {i, 3'd0};
    /* verilator lint_on UNUSEDSIGNAL */
    assign t = t_t0[7:0];
    assign s = 10'h108;
    assign c = 4'd6;
    assign u = Step_0_y;
    assign d = Step_1_y;
    assign w = Step_2_y;
endmodule
