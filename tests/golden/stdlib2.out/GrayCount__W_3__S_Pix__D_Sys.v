// GrayCount::<3, Pix, Sys>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module GrayCount__W_3__S_Pix__D_Sys (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg [2:0] code;
    initial code = 3'd0;
    (* ASYNC_REG = "TRUE" *) reg [2:0] first;
    initial first = 3'd0;
    (* ASYNC_REG = "TRUE" *) reg [2:0] second;
    initial second = 3'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] y_t0 = {second[2:1], ^(second >> 0)};
    wire [2:0] y_t1 = {y_t0[2], {^(second >> 1), y_t0[0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            first <= 3'd0;
            second <= 3'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            code <= 3'd0;
        end else begin
            code <= x ^ x >> 1;
        end
    end
`ifndef SYNTHESIS
    wire [2:0] before_y;
    past__N_1__T_u3__D_Pix \before (.pclk(pclk), .prst(prst), .x(x), .y(before_y));
    wire stable_0_y;
    stable__T_u3__D_Pix stable_0 (.pclk(pclk), .prst(prst), .x(x), .y(stable_0_y));
    wire _t0 = stable_0_y | (x == before_y + 3'd1) | (x == before_y - 3'd1);
    always @(posedge pclk) begin
        if (!(prst)) begin
            if (!_t0) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = {^(second >> 2), y_t1[1:0]};
endmodule
