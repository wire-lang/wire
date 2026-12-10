// stable::<u<5>, Rd>  (<std>/root.wire)
`timescale 1ns / 1ns
module stable__T_u5__D_Rd (
    /* verilator lint_off SYNCASYNCNET */
    input wire rclk,
    input wire rrst_n,
    input wire [4:0] x,
    output wire y
);
    reg armed;
    wire [4:0] delay_0_y;
    delay__N_1__T_u5__D_Rd delay_0 (.rclk(rclk), .x(x), .y(delay_0_y));
    always @(posedge rclk or negedge rrst_n) begin
        if (!rrst_n) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    assign y = ~armed | (x == delay_0_y);
    /* verilator lint_on SYNCASYNCNET */
endmodule
