`timescale 1ns / 1ns
module GrayCount__W_4__S_Sys__D_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] code;
    initial code = 4'd0;
    reg [3:0] first;
    initial first = 4'd0;
    reg [3:0] second;
    initial second = 4'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] y_t0 = {second[3:1], ^(second >> 0)};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] y_t1 = {y_t0[3:2], {^(second >> 1), y_t0[0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] y_t2 = {y_t1[3], {^(second >> 2), y_t1[1:0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] before_y;
    wire stable_0_y;
    wire _t0 = stable_0_y | (x == before_y + 4'd1) | (x == before_y - 4'd1);
    always @(posedge clk) begin
        if (rst) begin
            code <= 4'd0;
        end else begin
            code <= x ^ x >> 1;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            first <= 4'd0;
            second <= 4'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    past__N_1__T_u4__D_Sys \before (.clk(clk), .rst(rst), .x(x), .y(before_y));
    stable__T_u4__D_Sys stable_0 (.clk(clk), .rst(rst), .x(x), .y(stable_0_y));
`ifndef SYNTHESIS
    always @(posedge clk) begin
        if (!(rst)) begin
            if (!_t0) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = {^(second >> 3), y_t2[2:0]};
endmodule
