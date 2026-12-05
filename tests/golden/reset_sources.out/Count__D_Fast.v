`timescale 1ns / 1ns
module Count__D_Fast (
    input wire fclk,
    input wire frst,
    output wire [3:0] count,
    output wire async_reset
);
    /* verilator lint_off SYNCASYNCNET */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t0 = c;
    wire _t5 = 1'd1;
    wire _t1 = _t5;
    wire [3:0] _t3 = 4'd1;
    wire [3:0] _t4 = c + _t3;
    always @(posedge fclk or posedge frst) begin
        if (frst) begin
            c <= 4'd0;
        end else begin
            c <= _t4;
        end
    end
    assign count = _t0;
    assign async_reset = _t1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
